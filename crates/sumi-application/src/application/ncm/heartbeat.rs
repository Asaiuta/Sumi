//! Heartbeat is an account-owned queue, independent of shuffle.
use super::{
    browse,
    native_operations::{checked, require_user},
    *,
};
use crate::application::{
    catalog::CatalogTrack,
    playback::{load, queue_order},
};

impl NcmService {
    pub fn start_heartbeat(&self, user: u64, revision: u64) -> Result<Ticket<()>, AppError> {
        self.perform_with_intent(false, true, move |context| async move {
            require_user(&context, user)?;
            if context.revision != revision {
                return Err(AppError::Conflict("播放账号已变更".into()));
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
            let query = Query::new().cookie(context.cookie.as_deref().unwrap_or_default());
            let lists = checked(
                context
                    .client
                    .user_playlist(
                        &query
                            .clone()
                            .param("uid", &user.to_string())
                            .param("limit", "1"),
                    )
                    .await?,
            )?;
            let playlist = lists["playlist"]
                .as_array()
                .and_then(|rows| rows.first())
                .and_then(|row| row["id"].as_u64())
                .filter(|id| *id > 0)
                .ok_or_else(|| AppError::NotFound("暂无可用的心动种子歌曲".into()))?;
            let seed = match seed {
                Some(seed) => seed,
                None => {
                    let likes = checked(
                        context
                            .client
                            .likelist(&query.clone().param("uid", &user.to_string()))
                            .await?,
                    )?;
                    let ids = likes["ids"]
                        .as_array()
                        .ok_or_else(|| AppError::Upstream("红心列表缺少歌曲标识".into()))?;
                    use rand::seq::IteratorRandom;
                    let id = ids
                        .iter()
                        .filter_map(serde_json::Value::as_u64)
                        .filter(|id| *id > 0)
                        .choose(&mut rand::thread_rng())
                        .ok_or_else(|| AppError::NotFound("暂无可用的心动种子歌曲".into()))?;
                    crate::TrackId::Ncm(id)
                }
            };
            let body = checked(
                context
                    .client
                    .playmode_intelligence_list(
                        &query
                            .param("id", &seed.local().to_string())
                            .param("sid", &seed.local().to_string())
                            .param("pid", &playlist.to_string())
                            .param("count", "1"),
                    )
                    .await?,
            )?;
            let rows = body["data"]
                .as_array()
                .ok_or_else(|| AppError::Upstream("心动响应缺少曲目列表".into()))?;
            let mut seen = std::collections::HashSet::new();
            let tracks = rows
                .iter()
                .filter_map(|row| browse::song(&row["songInfo"]))
                .filter(|track| seen.insert(track.id))
                .take(500)
                .map(CatalogTrack::into_queue_track)
                .collect::<Vec<_>>();
            let mut entries = crate::application::queue::online::inputs(Some(user), tracks)?;
            let first = entries
                .first()
                .ok_or_else(|| AppError::NotFound("心动模式暂无可播放曲目".into()))?;
            let track = first
                .online_track()
                .ok_or_else(|| AppError::InvalidInput("心动歌曲缺少标识".into()))?
                .clone();
            let stream_path = resolution::resolve(&context, queue_resolver::request(&track), false)
                .await?
                .stream_url;
            entries[0] = crate::app_database::QueueEntryInput::resolved_online(stream_path, track);
            context
                .commit(move |state| {
                    crate::application::queue::cancel_pending_entry_before_queue_mutation(
                        state, None,
                    )?;
                    state
                        .app_db
                        .replace_online_queue("active", &entries, Some(user))
                        .map_err(AppError::Failed)?;
                    state
                        .player
                        .lock()
                        .set_shuffle_mode(crate::player::ShuffleMode::Off);
                    queue_order::queue_order_changed(state);
                    let first = state
                        .app_db
                        .queue_entry_at_position("active", 0)
                        .map_err(AppError::Failed)?
                        .ok_or_else(|| AppError::NotFound("心动列表为空".into()))?;
                    load::load_queue_entry_for_playback(state, first, true)
                        .map_err(AppError::Failed)?;
                    Ok(())
                })
                .await
        })
    }

    pub fn exit_heartbeat(&self) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            owned.playback.intent.fetch_add(1, Ordering::AcqRel);
            owned
                .app_db
                .set_heartbeat_user(None)
                .map_err(AppError::Failed)?;
            owned.playback.heartbeat_user.store(0, Ordering::Release);
            owned.changes.publish(&[Domain::Transport]);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app_database::NcmAccountUpsert,
        application::{AppOptions, AppRuntime},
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
        app.ncm()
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
        assert!(app
            .queue()
            .entries()
            .unwrap()
            .blocking_result()
            .unwrap()
            .is_empty());
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
