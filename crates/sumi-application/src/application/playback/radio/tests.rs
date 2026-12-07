use super::*;
use crate::application::ncm::browse;
use crate::{
    app_database::NcmAccountUpsert,
    application::{
        AppOptions, AppRuntime,
        playback::{queue_order, queue_preload},
    },
};
use std::time::Duration;

fn account(user_id: i64) -> NcmAccountUpsert {
    NcmAccountUpsert {
        user_id,
        cookie: "fixture".into(),
        nickname: None,
        avatar_url: None,
        vip_type: None,
        level: None,
        signin_at_ms: None,
    }
}
fn tracks(ids: &[u64]) -> VecDeque<CatalogTrack> {
    ids.iter()
        .map(|id| browse::song(&serde_json::json!({"id":id,"name":format!("Song {id}")})).unwrap())
        .collect()
}
fn fixture() -> (AppRuntime, AppServices, std::path::PathBuf) {
    let directory = std::env::temp_dir().join(format!("sumi-fm-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    app.accounts()
        .save(account(7))
        .unwrap()
        .blocking_result()
        .unwrap();
    let state = app.state().unwrap();
    *state.playback.radio.state.lock() = Pool {
        user: Some(7),
        generation: 1,
        tracks: tracks(&[10]),
        ..Default::default()
    };
    (owner, app, directory)
}

#[test]
fn held_refill_survives_pause_and_seek_and_coalesces_to_four_unique_tracks() {
    let (owner, app, directory) = fixture();
    let (entered, wait_entered) = std::sync::mpsc::channel();
    let (release, held) = tokio::sync::oneshot::channel();
    let first = NcmRequestRunner::new(app.clone())
        .perform(false, move |context| async move {
            fill_with(&context, 1, move |_| async move {
                entered.send(()).unwrap();
                held.await.unwrap();
                Ok(tracks(&[10, 11, 11, 12, 13, 14]))
            })
            .await
        })
        .unwrap();
    wait_entered.recv_timeout(Duration::from_secs(3)).unwrap();
    let second = NcmRequestRunner::new(app.clone())
        .perform(false, |context| async move {
            fill_with(&context, 1, |_| async {
                panic!("concurrent refill dispatched a second request")
            })
            .await
        })
        .unwrap();
    app.playback().pause().unwrap().blocking_result().unwrap();
    app.playback().seek(0.0).unwrap().blocking_result().unwrap();
    release.send(()).unwrap();
    first.blocking_result().unwrap();
    second.blocking_result().unwrap();
    assert_eq!(
        app.state()
            .unwrap()
            .playback
            .radio
            .state
            .lock()
            .tracks
            .iter()
            .map(|track| track.id.ncm().unwrap())
            .collect::<Vec<_>>(),
        [10, 11, 12, 13]
    );
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn account_round_trip_rejects_held_refill_and_exits_mode() {
    let (owner, app, directory) = fixture();
    let (entered, wait_entered) = std::sync::mpsc::channel();
    let (release, held) = tokio::sync::oneshot::channel();
    let request = NcmRequestRunner::new(app.clone())
        .perform(false, move |context| async move {
            fill_with(&context, 1, move |_| async move {
                entered.send(()).unwrap();
                held.await.unwrap();
                Ok(tracks(&[11, 12]))
            })
            .await
        })
        .unwrap();
    wait_entered.recv_timeout(Duration::from_secs(3)).unwrap();
    app.accounts()
        .save(account(8))
        .unwrap()
        .blocking_result()
        .unwrap();
    app.accounts()
        .save(account(7))
        .unwrap()
        .blocking_result()
        .unwrap();
    release.send(()).unwrap();
    assert!(matches!(
        request.blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(!app.state().unwrap().playback.radio.active());
    assert!(
        app.state()
            .unwrap()
            .playback
            .radio
            .state
            .lock()
            .tracks
            .is_empty()
    );
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn automatic_next_reports_resolution_failure_without_consuming_the_pool() {
    let (owner, app, directory) = fixture();
    let state = app.state().unwrap();
    {
        let mut pool = state.playback.radio.state.lock();
        let mut invalid = tracks(&[11]).pop_front().unwrap();
        invalid.id = crate::TrackId::Qq(*b"001qvvgF38HVc4");
        pool.tracks.push_back(invalid);
    }
    let mut events = app.playback().events().unwrap();
    advance_on_end(&state);
    let error = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if let crate::application::messages::Event::LoadError(error) =
                        events.recv().await.unwrap()
                    {
                        break error;
                    }
                }
            })
            .await
            .unwrap()
        });
    assert!(error.contains("Track is not a NetEase track"));
    assert_eq!(state.playback.radio.state.lock().tracks.len(), 2);
    drop(state);
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn fm_does_not_mutate_queue_snapshot_and_locks_shuffle_repeat_and_previous() {
    let (owner, app, directory) = fixture();
    let state = app.state().unwrap();
    state
        .app_db
        .replace_queue_entries("active", &["local-one.wav".into(), "local-two.wav".into()])
        .unwrap();
    let entry = state
        .app_db
        .queue_entry_at_position("active", 0)
        .unwrap()
        .unwrap();
    state
        .app_db
        .upsert_queue_snapshot(
            Some(entry.entry_id),
            Some("local-one.wav"),
            None,
            false,
            false,
        )
        .unwrap();
    let shared = std::sync::Arc::clone(&state.player_shared);
    shared.test_track_identity().current_path = Some("fm-track.wav".into());
    queue_order::sync_queue_snapshot_from_shared(&state, &shared);
    assert_eq!(
        state
            .app_db
            .get_queue_snapshot()
            .unwrap()
            .unwrap()
            .current_entry_id,
        Some(entry.entry_id)
    );
    assert_eq!(state.app_db.list_queue_entries("active").unwrap().len(), 2);
    assert_eq!(
        app.playback()
            .shuffle(crate::player::ShuffleMode::On)
            .unwrap()
            .blocking_result()
            .unwrap()
            .shuffle_mode,
        crate::player::ShuffleMode::Off
    );
    assert_eq!(
        app.playback()
            .repeat(crate::player::RepeatMode::One)
            .unwrap()
            .blocking_result()
            .unwrap()
            .repeat_mode,
        crate::player::RepeatMode::Off
    );
    assert!(matches!(
        app.queue().previous().unwrap().blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(
        queue_preload::queue_next_from_persistent_queue(&state)
            .unwrap()
            .is_none()
    );
    let replacement = directory.join("local-new.wav");
    std::fs::write(&replacement, []).unwrap();
    app.queue()
        .replace(vec![crate::application::queue::QueueSource {
            path: replacement.to_string_lossy().into_owned(),
            source_key: None,
        }])
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(!state.playback.radio.active());
    drop(state);
    owner.shutdown().unwrap();
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    assert!(
        app.playback()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap()
            .fm
            .is_none()
    );
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}
