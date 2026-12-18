//! Playback-owned FM pool outside the persistent queue. Refill has no transport intent.
use super::{PlaybackService, load};
use crate::application::{
    AppError, AppServices,
    catalog::CatalogTrack,
    changes::Domain,
    jobs::Ticket,
    ncm::{
        NcmRequestRunner, RequestContext,
        radio::{self as provider, FmOptions},
        types::PersonalFmTrashRequest,
    },
    queue::QueueStart,
    state::AppState,
};
use parking_lot::Mutex;
use std::{
    collections::VecDeque,
    future::Future,
    sync::{Arc, atomic::Ordering},
};

#[derive(Default)]
pub(crate) struct Radio {
    state: Mutex<Pool>,
    fetch: tokio::sync::Mutex<()>,
    prefetch: Mutex<Option<u64>>,
}

#[derive(Default)]
struct Pool {
    user: Option<u64>,
    generation: u64,
    options: FmOptions,
    tracks: VecDeque<CatalogTrack>,
}

impl Radio {
    pub(crate) fn options(&self) -> Option<FmOptions> {
        let pool = self.state.lock();
        pool.user.map(|_| pool.options.clone())
    }
    pub(crate) fn active(&self) -> bool {
        self.state.lock().user.is_some()
    }
    pub(crate) fn exit(&self) -> bool {
        let mut pool = self.state.lock();
        let active = pool.user.take().is_some();
        pool.generation = pool.generation.wrapping_add(1);
        pool.tracks.clear();
        *self.prefetch.lock() = None;
        active
    }
}

pub(super) fn reload_current_at(
    state: &Arc<AppState>,
    start_position: f64,
) -> Result<bool, AppError> {
    let (user, generation, track) = {
        let pool = state.playback.radio.state.lock();
        let Some(user) = pool.user else {
            return Ok(false);
        };
        let Some(track) = pool.tracks.front().cloned() else {
            return Ok(false);
        };
        (user, pool.generation, track)
    };
    let owned = Arc::clone(state);
    let services = AppServices::from_state(state);
    let _ = NcmRequestRunner::new(services).perform_with_intent(
        false,
        true,
        move |context| async move {
            crate::application::ncm::native_operations::require_user(&context, user)?;
            let resolved =
                crate::application::ncm::queue_resolver::resolve_catalog_track(&context, &track)
                    .await;
            let resolved = match resolved {
                Ok(resolved) => resolved,
                Err(error) => {
                    if !matches!(
                        error,
                        AppError::Conflict(_) | AppError::Cancelled | AppError::Closing
                    ) {
                        owned.changes.publish_event(
                            crate::application::messages::Event::LoadError(error.to_string()),
                        );
                    }
                    return Err(error);
                }
            };
            context
                .commit(move |state| {
                    let pool = state.playback.radio.state.lock();
                    check_pool(&pool, generation)?;
                    drop(pool);
                    load::load_public_path_for_playback_at(
                        state,
                        &resolved.stream_url,
                        true,
                        "personal_fm",
                        start_position,
                    )?;
                    Ok(())
                })
                .await
        },
    )?;
    Ok(true)
}

impl PlaybackService {
    pub fn start_fm(
        &self,
        user: u64,
        revision: u64,
        options: FmOptions,
    ) -> Result<Ticket<()>, AppError> {
        options.validate()?;
        NcmRequestRunner::new(self.0.clone()).perform_with_intent(
            false,
            true,
            move |context| async move {
                crate::application::ncm::native_operations::require_user(&context, user)?;
                if context.revision != revision {
                    return Err(AppError::Conflict(
                        "The playback account has changed".into(),
                    ));
                }
                let tracks = provider::fetch(&context, &options).await?;
                let first = tracks.front().ok_or_else(|| {
                    AppError::NotFound("No playable tracks are available in Personal FM".into())
                })?;
                let resolved =
                    crate::application::ncm::queue_resolver::resolve_catalog_track(&context, first)
                        .await?;
                context
                    .commit(move |state| {
                        state
                            .app_db
                            .set_heartbeat_user(None)
                            .map_err(AppError::Database)?;
                        state.playback.heartbeat_user.store(0, Ordering::Release);
                        {
                            let player = state.player.lock();
                            player.cancel_preload();
                            player
                                .shared_state()
                                .preload
                                .queue_preload_disabled
                                .store(true, Ordering::Release);
                        }
                        {
                            let mut pool = state.playback.radio.state.lock();
                            pool.generation = pool.generation.wrapping_add(1);
                            pool.user = Some(user);
                            pool.options = options;
                            pool.tracks = tracks;
                        }
                        // FM is active before loading: snapshot persistence must not overwrite the user's queue cursor.
                        let result = load::load_public_path_for_playback(
                            state,
                            &resolved.stream_url,
                            true,
                            "personal_fm",
                        );
                        if result.is_err() {
                            exit(state);
                        }
                        state.changes.publish(&[Domain::Transport]);
                        result?;
                        schedule_refill(state);
                        Ok(())
                    })
                    .await
            },
        )
    }

    pub fn next_fm(&self, trash: bool) -> Result<Ticket<QueueStart>, AppError> {
        NcmRequestRunner::new(self.0.clone()).perform_with_intent(
            false,
            true,
            move |context| async move {
                let (user, generation, current) = context
                    .commit(|state| {
                        let pool = state.playback.radio.state.lock();
                        let user = pool
                            .user
                            .ok_or_else(|| AppError::Conflict("Personal FM has ended".into()))?;
                        Ok((
                            user,
                            pool.generation,
                            pool.tracks.front().map(|track| track.id),
                        ))
                    })
                    .await?;
                crate::application::ncm::native_operations::require_user(&context, user)?;
                if trash && let Some(song_id) = current {
                    let seconds = context.state.player_shared.current_time_secs();
                    let service = NcmRequestRunner::new(AppServices::from_state(&context.state));
                    let request = PersonalFmTrashRequest {
                        user_id: user,
                        song_id,
                        played_secs: Some(seconds),
                    };
                    let revision = context.revision;
                    if let Err(error) = service.perform(true, move |context| async move {
                        if context.revision != revision {
                            return Err(AppError::Conflict("The FM account has changed".into()));
                        }
                        if let Err(error) =
                            crate::application::ncm::tracks::trash_ncm_personal_fm_track(
                                &context, request,
                            )
                            .await
                        {
                            log::warn!("FM trash failed: {error}");
                        }
                        Ok(())
                    }) {
                        log::warn!("FM trash admission failed: {error}");
                    }
                }
                // Fill intentionally drops the playback intent. Pause/seek may retire
                // this next-track load, but never its useful account-bound refill.
                let mut refill_context = context.clone();
                refill_context.clear_playback_intent();
                fill(&refill_context, generation).await?;
                let candidate = context
                    .commit(move |state| {
                        let pool = state.playback.radio.state.lock();
                        check_pool(&pool, generation)?;
                        pool.tracks.get(1).cloned().ok_or_else(|| {
                            AppError::NotFound(
                                "No more tracks are available in Personal FM. Try again".into(),
                            )
                        })
                    })
                    .await?;
                let resolved = crate::application::ncm::queue_resolver::resolve_catalog_track(
                    &context, &candidate,
                )
                .await?;
                context
                    .commit(move |state| {
                        {
                            let pool = state.playback.radio.state.lock();
                            check_pool(&pool, generation)?;
                            if pool.tracks.get(1).map(|track| track.id) != Some(candidate.id) {
                                return Err(AppError::Conflict("The FM track has changed".into()));
                            }
                        }
                        let (snapshot, _) = load::load_public_path_for_playback(
                            state,
                            &resolved.stream_url,
                            true,
                            "personal_fm",
                        )?;
                        state.playback.radio.state.lock().tracks.pop_front();
                        schedule_refill(state);
                        Ok(QueueStart {
                            snapshot,
                            from_preload: false,
                        })
                    })
                    .await
            },
        )
    }
}

pub(crate) fn advance_on_end(state: &Arc<AppState>) {
    let generation = state.playback.radio.state.lock().generation;
    let shared = std::sync::Arc::clone(&state.player_shared);
    let load = shared.loading.load_generation.load(Ordering::Acquire);
    let owned = state.clone();
    let service = PlaybackService::new(AppServices::from_state(state));
    let ticket = service.next_fm(false);
    // Own the completion as well as admission; provider errors must reach the UI.
    let result = state.playback.jobs.spawn_drain(async move {
        let result = match ticket {
            Ok(ticket) => ticket.result().await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            if matches!(
                error,
                AppError::Conflict(_) | AppError::Cancelled | AppError::Closing
            ) {
                return Ok(());
            }
            log::warn!("FM automatic next failed: {error}");
            let commit = owned.clone();
            owned
                .control
                .submit_wait(move || {
                    let pool = commit.playback.radio.state.lock();
                    if check_pool(&pool, generation).is_ok()
                        && shared.loading.load_generation.load(Ordering::Acquire) == load
                    {
                        commit.changes.publish_event(
                            crate::application::messages::Event::LoadError(error.to_string()),
                        );
                    }
                    Ok(())
                })
                .await?
                .result()
                .await?;
        }
        Ok(())
    });
    if let Err(error) = result {
        log::warn!("FM automatic next admission failed: {error}");
    }
}

fn check_pool(pool: &Pool, generation: u64) -> Result<(), AppError> {
    if pool.user.is_none() || pool.generation != generation {
        Err(AppError::Conflict("Personal FM has changed".into()))
    } else {
        Ok(())
    }
}

async fn fill(context: &RequestContext, generation: u64) -> Result<(), AppError> {
    fill_with(context, generation, |options| async move {
        provider::fetch(context, &options).await
    })
    .await
}

async fn fill_with<F, Fut>(
    context: &RequestContext,
    generation: u64,
    send: F,
) -> Result<(), AppError>
where
    F: FnOnce(FmOptions) -> Fut,
    Fut: Future<Output = Result<VecDeque<CatalogTrack>, AppError>>,
{
    let _lock = context.state.playback.radio.fetch.lock().await;
    let options = context
        .commit(move |state| {
            let pool = state.playback.radio.state.lock();
            check_pool(&pool, generation)?;
            Ok((pool.tracks.len() <= 1).then(|| pool.options.clone()))
        })
        .await?;
    let Some(options) = options else {
        return Ok(());
    };
    let fresh = send(options).await?;
    context
        .commit(move |state| {
            let mut pool = state.playback.radio.state.lock();
            check_pool(&pool, generation)?;
            for track in fresh {
                if pool.tracks.len() == 4 {
                    break;
                }
                if !pool.tracks.iter().any(|item| item.id == track.id) {
                    pool.tracks.push_back(track);
                }
            }
            Ok(())
        })
        .await
}

struct RefillLease {
    state: Arc<AppState>,
    generation: u64,
}
impl Drop for RefillLease {
    fn drop(&mut self) {
        let mut pending = self.state.playback.radio.prefetch.lock();
        if *pending == Some(self.generation) {
            *pending = None;
        }
    }
}

pub(crate) fn schedule_refill(state: &Arc<AppState>) {
    let generation = {
        let pool = state.playback.radio.state.lock();
        if pool.user.is_none() || pool.tracks.len() > 1 {
            return;
        }
        pool.generation
    };
    {
        let mut pending = state.playback.radio.prefetch.lock();
        if pending.is_some() {
            return;
        }
        *pending = Some(generation);
    }
    let lease = RefillLease {
        state: state.clone(),
        generation,
    };
    let result = NcmRequestRunner::new(AppServices::from_state(state)).perform(
        false,
        move |context| async move {
            let _lease = lease;
            if let Err(error) = fill(&context, generation).await {
                log::warn!("FM refill failed: {error}");
            }
            Ok(())
        },
    );
    if let Err(error) = result {
        log::warn!("FM refill admission failed: {error}");
    }
}

pub(crate) fn exit(state: &Arc<AppState>) {
    if state.playback.radio.exit() {
        state.playback.advance_intent();
        {
            let player = state.player.lock();
            player.cancel_preload();
            player
                .shared_state()
                .preload
                .queue_preload_disabled
                .store(false, Ordering::Release);
        }
        state.changes.publish(&[Domain::Transport]);
    }
}

#[cfg(test)]
mod tests;
