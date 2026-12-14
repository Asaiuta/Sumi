//! Comment paging and request lifetime; account rules belong to the NetEase adapter.
mod providers;

use super::{
    AppError, AppServices,
    jobs::{Cancellation, Ticket},
    ncm,
};
use crate::TrackId;
use serde::Serialize;
use std::{
    future::Future,
    time::{Duration, Instant},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

const COMMENT_PAGE_SIZE: usize = 20;
const MAX_COMMENT_PAGE_SIZE: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentKind {
    Hot,
    Latest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentSource {
    #[default]
    Netease,
    QqMusic,
    Kugou,
}

impl CommentSource {
    pub fn for_track(track: Option<TrackId>) -> Self {
        match track {
            Some(TrackId::Qq(_)) => Self::QqMusic,
            Some(TrackId::Kugou(_)) => Self::Kugou,
            _ => Self::Netease,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CommentsRequest {
    pub source: CommentSource,
    pub kind: CommentKind,
    pub song_id: Option<TrackId>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct CommentLikeRequest {
    pub song_id: Option<TrackId>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub comment_id: String,
    pub liked: bool,
}

impl CommentLikeRequest {
    pub fn for_song(song_id: TrackId, comment_id: String, liked: bool) -> Self {
        Self {
            song_id: Some(song_id),
            title: None,
            artist: None,
            comment_id,
            liked,
        }
    }

    pub fn for_metadata(
        title: String,
        artist: Option<String>,
        comment_id: String,
        liked: bool,
    ) -> Self {
        Self {
            song_id: None,
            title: Some(title),
            artist,
            comment_id,
            liked,
        }
    }
}

impl CommentsRequest {
    pub fn for_song(song_id: TrackId, kind: CommentKind, offset: usize) -> Self {
        Self {
            source: CommentSource::for_track(Some(song_id)),
            kind,
            song_id: Some(song_id),
            title: None,
            artist: None,
            limit: COMMENT_PAGE_SIZE,
            offset,
        }
    }

    pub fn for_metadata(
        title: String,
        artist: Option<String>,
        kind: CommentKind,
        offset: usize,
    ) -> Self {
        Self {
            source: CommentSource::Netease,
            kind,
            song_id: None,
            title: Some(title),
            artist,
            limit: COMMENT_PAGE_SIZE,
            offset,
        }
    }

    pub fn for_metadata_from(
        source: CommentSource,
        title: String,
        artist: Option<String>,
        kind: CommentKind,
        offset: usize,
    ) -> Self {
        Self {
            source,
            kind,
            song_id: None,
            title: Some(title),
            artist,
            limit: COMMENT_PAGE_SIZE,
            offset,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CommentPage {
    pub items: Vec<Comment>,
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Comment {
    pub id: String,
    pub user: Option<String>,
    pub avatar_url: Option<String>,
    pub content: String,
    pub time: Option<i64>,
    pub location: Option<String>,
    pub liked_count: u64,
    pub liked: bool,
    pub images: Vec<String>,
    pub replies: Vec<CommentReply>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CommentReply {
    pub user: Option<String>,
    pub content: String,
}

#[derive(Clone)]
pub struct CommentService(AppServices);

#[derive(Clone, Copy)]
pub(crate) struct PageWindow {
    pub limit: usize,
    pub offset: i64,
}

impl CommentService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn page(
        &self,
        request: CommentsRequest,
        cancel: Cancellation,
    ) -> Result<Ticket<CommentPage>, AppError> {
        let window = PageWindow {
            limit: request.limit.clamp(1, MAX_COMMENT_PAGE_SIZE),
            offset: i64::try_from(request.offset)
                .map_err(|_| AppError::InvalidInput("Comment offset is too large".into()))?,
        };
        if request.source == CommentSource::Kugou && request.kind == CommentKind::Latest {
            return Err(AppError::InvalidInput(
                "Kugou currently provides hot comments only".into(),
            ));
        }
        let services = self.0.clone();
        let provider_client = self.0.state()?.network.clients.load_full().provider.clone();
        self.start(cancel, move |deadline| async move {
            if request.source == CommentSource::Netease {
                ncm::comments::page(&services, request, window, deadline).await
            } else {
                providers::comments(request, window, &provider_client).await
            }
        })
    }

    /// A like is a NetEase mutation. Closing a dialog does not undo an accepted write.
    pub fn set_liked(&self, request: CommentLikeRequest) -> Result<Ticket<bool>, AppError> {
        let services = self.0.clone();
        self.start(Cancellation::default(), move |deadline| async move {
            ncm::comments::set_liked(&services, request, deadline).await
        })
    }

    fn start<T, F, Fut>(&self, cancel: Cancellation, operation: F) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: FnOnce(Instant) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        cancel.check()?;
        let state = self.0.state()?;
        let closing = state.closing.clone();
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        state.online.jobs.spawn_drain(async move {
            run_request(&closing, &cancel, deadline, operation(deadline)).await
        })
    }
}

async fn run_request<T>(
    closing: &Cancellation,
    cancel: &Cancellation,
    deadline: Instant,
    request: impl Future<Output = Result<T, AppError>>,
) -> Result<T, AppError> {
    let result = tokio::select! {
        biased;
        _ = closing.cancelled() => return Err(AppError::Cancelled),
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        result = tokio::time::timeout_at(deadline.into(), request) =>
            result.map_err(|_| AppError::Timeout("Comment request timed out".into()))?,
    };
    closing.check()?;
    cancel.check()?;
    if Instant::now() >= deadline {
        return Err(AppError::Timeout("Comment request timed out".into()));
    }
    result
}

#[cfg(test)]
mod tests;
