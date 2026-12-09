//! Anonymous QQ/Kugou operations. Account-bound NetEase work belongs to NcmService.
use super::service::run_catalog_fetch;
use super::{
    CatalogCollectionPage, CollectionContinuation, CollectionQuery, Provider,
    ResolvedCatalogStream, catalog_error,
};
use crate::application::{
    AppError, AppServices,
    jobs::{Cancellation, Ticket},
    providers::http,
};
use crate::track_metadata::ProviderTrackMetadata;
use std::{sync::Arc, time::Duration};

const REQUEST_DEADLINE: Duration = Duration::from_secs(12);

#[derive(Clone)]
pub struct PublicCatalogService(AppServices);

impl PublicCatalogService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn collection_page(
        &self,
        query: CollectionQuery,
        continuation: Option<CollectionContinuation>,
        cancel: Cancellation,
    ) -> Result<Ticket<CatalogCollectionPage>, AppError> {
        let request = query.page_from(continuation).map_err(catalog_error)?;
        if query.collection().provider() == Provider::Ncm {
            return Err(AppError::InvalidInput(
                "NCM collection details must use the NCM application adapter".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
        let client = http::http_client().clone();
        state.online.jobs.spawn_drain(async move {
            run_catalog_fetch(
                &owned.closing,
                &cancel,
                deadline,
                super::collection_service::fetch_page(&client, request),
            )
            .await
        })
    }

    /// Resolve a public QQ or Kugou stream URL without account credentials.
    pub fn resolve_stream(
        &self,
        track_id: crate::TrackId,
        metadata: Option<ProviderTrackMetadata>,
        requested_level: Option<crate::stream_quality::QualityPreference>,
        cancel: Cancellation,
    ) -> Result<Ticket<ResolvedCatalogStream>, AppError> {
        if track_id.ncm().is_some() {
            return Err(AppError::InvalidInput(
                "NCM streams must use the NCM playback resolver".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
        let client = http::http_client().clone();
        state.online.jobs.spawn_drain(async move {
            let stream = run_catalog_fetch(&owned.closing, &cancel, deadline, async {
                match track_id {
                    crate::TrackId::Qq(_) => {
                        super::stream::qq::resolve(&client, track_id, metadata, requested_level)
                            .await
                    }
                    crate::TrackId::Kugou(_) => {
                        super::stream::kugou::resolve(&client, track_id, metadata, requested_level)
                            .await
                    }
                    crate::TrackId::Ncm(_) => unreachable!("NCM streams are rejected above"),
                }
            })
            .await?;
            owned.online.stream_qualities.lock().insert(
                stream.track_id,
                stream.url.clone(),
                stream.quality,
            );
            Ok(stream)
        })
    }

    pub fn lyrics(
        &self,
        track_id: crate::TrackId,
        metadata: Option<ProviderTrackMetadata>,
        title: String,
        artist: Option<String>,
        duration_secs: Option<f64>,
        cancel: Cancellation,
    ) -> Result<Ticket<Vec<crate::application::lyrics::LyricLine>>, AppError> {
        if track_id.ncm().is_some() {
            return Err(AppError::InvalidInput(
                "NCM lyrics must use the NCM lyrics service".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
        let client = http::http_client().clone();
        state.online.jobs.spawn_drain(async move {
            run_catalog_fetch(
                &owned.closing,
                &cancel,
                deadline,
                super::stream::lyrics::resolve(
                    &client,
                    track_id,
                    metadata,
                    &title,
                    artist.as_deref(),
                    duration_secs,
                ),
            )
            .await
        })
    }
}
