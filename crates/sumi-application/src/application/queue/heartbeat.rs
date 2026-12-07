//! Account-owned heartbeat queue, independent of shuffle.
use super::QueueService;
use crate::application::{
    AppError,
    changes::Domain,
    jobs::Ticket,
    ncm::{NcmRequestRunner, heartbeat, queue_resolver},
};
use std::sync::atomic::Ordering;

impl QueueService {
    pub fn start_heartbeat(&self, user: u64, revision: u64) -> Result<Ticket<()>, AppError> {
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
                if context
                    .state
                    .playback
                    .heartbeat_user
                    .load(Ordering::Acquire)
                    == user
                {
                    return Ok(());
                }
                let seed = context
                    .commit(|state| {
                        let snapshot = {
                            let player = state.player.lock();
                            crate::application::state_view::capture_player_state(&player)
                        };
                        Ok(
                            crate::application::state_view::enrich_player_state(state, snapshot)
                                .track_id
                                .filter(|id| id.ncm().is_some()),
                        )
                    })
                    .await?;
                let tracks = heartbeat::fetch(&context, user, seed).await?;
                let first = tracks.first().ok_or_else(|| {
                    AppError::NotFound("No playable tracks are available in Heart Mode".into())
                })?;
                let stream_path = queue_resolver::resolve_catalog_track(&context, first)
                    .await?
                    .stream_url;
                let tracks = tracks
                    .into_iter()
                    .map(|track| track.into_queue_track())
                    .collect();
                let mut entries = crate::application::queue::online::inputs(Some(user), tracks)?;
                let first = entries.first().ok_or_else(|| {
                    AppError::NotFound("No playable tracks are available in Heart Mode".into())
                })?;
                let track = first
                    .online_track()
                    .ok_or_else(|| {
                        AppError::InvalidInput("A Heart Mode track has no identifier".into())
                    })?
                    .clone();
                entries[0] =
                    crate::app_database::QueueEntryInput::resolved_online(stream_path, track);
                context
                    .commit(move |state| {
                        QueueService::replace_entries_and_play_on_control(
                            state,
                            entries,
                            Some(user),
                            0,
                            Some(crate::player::ShuffleMode::Off),
                        )?;
                        Ok(())
                    })
                    .await
            },
        )
    }

    pub fn exit_heartbeat(&self) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            owned.playback.intent.fetch_add(1, Ordering::AcqRel);
            owned
                .app_db
                .set_heartbeat_user(None)
                .map_err(AppError::Database)?;
            owned.playback.heartbeat_user.store(0, Ordering::Release);
            owned.changes.publish(&[Domain::Transport]);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::application::catalog::CatalogTrack;
    use crate::{
        app_database::NcmAccountUpsert,
        application::{AppOptions, AppRuntime, playback::queue_order},
    };

    #[test]
    fn heartbeat_restores_for_owner_exits_without_replacing_and_retires_on_account_change() {
        let directory =
            std::env::temp_dir().join(format!("sumi-heartbeat-{}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let account = |user_id| NcmAccountUpsert {
            user_id,
            cookie: "fixture".into(),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        };
        app.accounts()
            .save(account(7))
            .unwrap()
            .blocking_result()
            .unwrap();
        let state = app.state().unwrap();
        let entries = crate::application::queue::online::inputs(
            Some(7),
            vec![
                CatalogTrack::unresolved(crate::TrackId::Ncm(10)).into_queue_track(),
                CatalogTrack::unresolved(crate::TrackId::Ncm(11)).into_queue_track(),
            ],
        )
        .unwrap();
        state
            .app_db
            .replace_online_queue("active", &entries, Some(7))
            .unwrap();
        queue_order::queue_order_changed(&state);
        assert!(
            app.playback()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .heartbeat
        );
        drop(state);
        owner.shutdown().unwrap();
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        assert!(
            app.playback()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .heartbeat
        );
        assert_eq!(
            app.playback()
                .shuffle(crate::player::ShuffleMode::On)
                .unwrap()
                .blocking_result()
                .unwrap()
                .shuffle_mode,
            crate::player::ShuffleMode::Off
        );
        let before = app.queue().entries().unwrap().blocking_result().unwrap();
        app.queue()
            .exit_heartbeat()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(
            !app.playback()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .heartbeat
        );
        let after = app.queue().entries().unwrap().blocking_result().unwrap();
        assert_eq!(
            before.iter().map(|row| row.entry_id).collect::<Vec<_>>(),
            after.iter().map(|row| row.entry_id).collect::<Vec<_>>()
        );
        app.accounts()
            .save(account(8))
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(
            app.queue()
                .entries()
                .unwrap()
                .blocking_result()
                .unwrap()
                .is_empty()
        );
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
