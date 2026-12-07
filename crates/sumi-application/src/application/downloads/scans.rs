//! At most one scan waiter, polled by the download supervisor itself.
use super::worker::control;
use crate::application::{
    AppError, AppServices,
    analysis::{
        library::LibraryScanMode,
        tasks::{TaskKind, TaskStatus},
    },
    state::AppState,
};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::time::Instant;

const RETRY: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(250);
type ScanWaiter = Pin<Box<dyn Future<Output = Result<(), AppError>> + Send>>;

pub(super) struct ScanDrain {
    current: Option<ScanWaiter>,
    after_root: Option<i64>,
    retry_at: Instant,
}

impl Default for ScanDrain {
    fn default() -> Self {
        Self {
            current: None,
            after_root: None,
            retry_at: Instant::now(),
        }
    }
}

impl ScanDrain {
    pub async fn admit(&mut self, state: &Arc<AppState>) -> Result<(), AppError> {
        if self.current.is_some() || Instant::now() < self.retry_at {
            return Ok(());
        }
        let after = self.after_root;
        let (root, retry_pending) = control(state, move |s| {
            let root = s.app_db.next_download_scan_root(after)?;
            // At the end of a round, only retained intents need backoff.
            let retry_pending = root.is_none()
                && after.is_some()
                && s.app_db.next_download_scan_root(None)?.is_some();
            Ok((root, retry_pending))
        })
        .await?;
        let Some(root) = root else {
            self.after_root = None;
            if retry_pending {
                self.retry_at = Instant::now() + RETRY;
            }
            return Ok(());
        };
        // Advance even on failure: one unavailable root cannot starve later roots.
        self.after_root = Some(root);
        let generation = state.downloads.files.generation();
        let owned = state.clone();
        self.current = Some(Box::pin(async move {
            let app = AppServices::from_state(&owned);
            let started = match app
                .analysis()
                .rescan_library(root, LibraryScanMode::Incremental)
            {
                Ok(ticket) => ticket.result().await,
                Err(error) => Err(error),
            };
            let task = match started {
                Ok(started) => Some(started.task_id),
                Err(AppError::NotFound(_)) => None,
                Err(error) => return Err(error),
            };
            if let Some(task) = task {
                loop {
                    owned.closing.check()?;
                    let status = app
                        .analysis()
                        .task(task, TaskKind::LibraryScan)?
                        .result()
                        .await?
                        .status;
                    match status {
                        TaskStatus::Success => break,
                        status if status.is_terminal() => return Ok(()),
                        _ => {}
                    }
                    tokio::select! {
                        _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
                        _ = tokio::time::sleep(POLL) => {}
                    }
                }
            }
            control(&owned, move |s| {
                // New publications/removals during this scan must retain their
                // durable intent, including changes to the same root.
                if s.downloads.files.generation() == generation {
                    s.app_db
                        .finish_download_scan(root)
                        .map_err(AppError::from)?;
                }
                Ok(())
            })
            .await
        }));
        Ok(())
    }

    pub async fn completed(&mut self) -> Result<(), AppError> {
        match &mut self.current {
            Some(waiter) => waiter.await,
            None => std::future::pending().await,
        }
    }

    pub fn release(&mut self) {
        self.current = None;
    }
}

#[cfg(test)]
mod tests;
