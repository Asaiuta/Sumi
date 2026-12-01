//! Short control operations around file I/O; a later user intent always wins.
use super::{apply_transport, load, source_access, Transport};
use crate::application::{state::AppState, state_view, AppError};
use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

pub(crate) struct Resume {
    intent: u64,
    path: String,
    position: f64,
    playing: bool,
    paused: bool,
    queue_entry: Option<i64>,
}

pub(crate) async fn suspend(state: &Arc<AppState>, id: String) -> Result<Option<Resume>, AppError> {
    let owned = state.clone();
    let stopped = state
        .control
        .submit_wait(move || {
            let snapshot = {
                let player = owned.player.lock();
                state_view::capture_player_state(&player)
            };
            let Some(path) = snapshot
                .file_path
                .filter(|p| source_access::same_media_identity(p, &id))
            else {
                return Ok(None);
            };
            if snapshot.is_loading {
                return Err(AppError::Conflict(
                    "Wait for the current track to finish loading".into(),
                ));
            }
            let queue_entry = owned.player_shared.current_queue_entry_id();
            let mut stop_error = apply_transport(&owned, Transport::Stop).err();
            if let Err(error) = owned.player.lock().release_stopped_file() {
                if stop_error.is_some() {
                    log::warn!("Could not retire stopped file after stop failed: {error}");
                } else {
                    stop_error = Some(AppError::Failed(error));
                }
            }
            Ok(Some((
                Resume {
                    intent: owned.playback.intent.load(Ordering::Acquire),
                    path,
                    position: snapshot.current_time,
                    playing: snapshot.is_playing,
                    paused: snapshot.is_paused,
                    queue_entry,
                },
                stop_error,
            )))
        })
        .await?
        .result()
        .await?;
    match stopped {
        Some((resume, Some(error))) => {
            // Stop may fail while persisting listening history after the device
            // has already stopped. Restore even on that partial failure.
            restore(state, resume).await?;
            Err(error)
        }
        Some((resume, None)) => Ok(Some(resume)),
        None => Ok(None),
    }
}

pub(crate) async fn restore(state: &Arc<AppState>, resume: Resume) -> Result<(), AppError> {
    if state.closing.is_cancelled() {
        return Ok(());
    }
    let owned = state.clone();
    let loaded = state
        .control
        .submit_wait(move || {
            if owned.playback.intent.load(Ordering::Acquire) != resume.intent {
                return Ok(None);
            }
            let (_, shared) = load::load_validated_path_for_playback(
                &owned,
                &resume.path,
                None,
                false,
                "tag_edit",
            )
            .map_err(AppError::Failed)?;
            shared.set_current_queue_entry_id(resume.queue_entry);
            let intent = owned.playback.intent.load(Ordering::Acquire);
            Ok(Some((resume, shared, intent)))
        })
        .await?
        .result()
        .await?;
    let Some((resume, shared, intent)) = loaded else {
        return Ok(());
    };
    let ready = async {
        while shared.loading.is_loading.load(Ordering::Acquire) {
            if state.closing.is_cancelled()
                || state.playback.intent.load(Ordering::Acquire) != intent
            {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        if let Some(error) = shared.loading.load_error.read().clone() {
            return Err(AppError::Failed(error));
        }
        Ok(true)
    };
    if !tokio::time::timeout(Duration::from_secs(10), ready)
        .await
        .map_err(|_| AppError::Timeout("Playback reload timed out after tag editing".into()))??
    {
        return Ok(());
    }
    let owned = state.clone();
    state
        .control
        .submit_wait(move || {
            if owned.playback.intent.load(Ordering::Acquire) != intent {
                return Ok(());
            }
            let mut player = owned.player.lock();
            player.seek(resume.position).map_err(AppError::Failed)?;
            if resume.playing {
                player.play().map_err(AppError::Failed)?;
            } else if resume.paused {
                player.pause().map_err(AppError::Failed)?;
            }
            drop(player);
            owned
                .changes
                .publish(&[crate::application::changes::Domain::Transport]);
            Ok(())
        })
        .await?
        .result()
        .await
}
