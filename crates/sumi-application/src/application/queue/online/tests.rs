use super::{Cancellation, QueueAction, QueueItem, QueueTrack};
use crate::track_metadata::ProviderTrackMetadata;
use crate::{
    TrackId,
    app_database::QueueEntrySource,
    application::{
        AppError, AppServices,
        ncm::types::NcmAccountIdentity,
        queue::QueueSource,
        state::AppState,
        test_support::{playback_test_state, write_wave},
    },
};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering, mpsc},
};

fn track(id: TrackId) -> QueueTrack {
    QueueTrack {
        id,
        metadata: ProviderTrackMetadata::for_track(id),
        display: Default::default(),
        title: "Fixture track".into(),
        artist: "Fixture artist".into(),
        album: "Fixture album".into(),
        duration_secs: 60.0,
        artwork_url: None,
    }
}

async fn finish(state: Arc<AppState>, directory: PathBuf) {
    state.playback.jobs.drain().await.unwrap();
    state.online.jobs.drain().await.unwrap();
    state.db_jobs.drain().await.unwrap();
    state.control.drain().unwrap();
    drop(state);
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn mixed_queue_starts_selected_local_occurrence_without_resolving_providers() {
    let (state, directory) = playback_test_state("mixed-queue-offline");
    let services = AppServices::from_state(&state);
    state.online.jobs.close();
    let path = directory.join("local.wav");
    write_wave(&path, 1);
    let local = QueueItem::Source(QueueSource {
        path: path.to_string_lossy().into_owned(),
        source_key: None,
    });
    let qq = TrackId::from_parts("qq", "003ABCD1234567").unwrap();
    let kugou = TrackId::from_parts("kugou", "0123456789abcdef0123456789abcdef").unwrap();
    let items = vec![
        local.clone(),
        QueueItem::Online(Box::new(track(qq))),
        local,
        QueueItem::Online(Box::new(track(kugou))),
    ];
    services
        .queue()
        .queue_items(items, None, QueueAction::Play(2), Cancellation::default())
        .unwrap()
        .result()
        .await
        .unwrap();
    let rows = state.app_db.list_queue_entries("active").unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].source.path(), rows[2].source.path());
    assert_eq!(
        state.player_shared.current_queue_entry_id(),
        Some(rows[2].entry_id)
    );
    for (index, id) in [(1, qq), (3, kugou)] {
        assert_eq!(rows[index].track_id(), Some(id));
        assert_eq!(rows[index].source.path(), None);
        assert_eq!(rows[index].title.as_deref(), Some("Fixture track"));
    }
    drop(services);
    finish(state, directory).await;
}

#[tokio::test]
async fn cancelled_mixed_queue_cannot_replace_the_current_list() {
    let (state, directory) = playback_test_state("mixed-queue-cancel");
    let services = AppServices::from_state(&state);
    let cancel = Cancellation::default();
    let path = directory.join("local.wav");
    write_wave(&path, 1);
    let (release, wait) = mpsc::channel();
    let blocker = state
        .control
        .submit(move || {
            wait.recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            Ok(())
        })
        .unwrap();
    let pending = services
        .queue()
        .queue_items(
            vec![QueueItem::Source(QueueSource {
                path: path.to_string_lossy().into_owned(),
                source_key: None,
            })],
            None,
            QueueAction::Play(0),
            cancel.clone(),
        )
        .unwrap();
    // Place cancellation after admission but before the asynchronous commit.
    let cancelled = state
        .control
        .submit(move || {
            cancel.cancel();
            Ok(())
        })
        .unwrap();
    release.send(()).unwrap();
    blocker.result().await.unwrap();
    cancelled.result().await.unwrap();
    assert!(matches!(pending.result().await, Err(AppError::Cancelled)));
    assert!(
        state
            .app_db
            .list_queue_entries("active")
            .unwrap()
            .is_empty()
    );
    drop(services);
    finish(state, directory).await;
}

#[tokio::test]
async fn anonymous_append_does_not_use_ncm_jobs_or_capture_an_account_owner() {
    let (state, directory) = playback_test_state("anonymous-queue-append");
    let services = AppServices::from_state(&state);
    state.online.account_revision.store(7, Ordering::Release);
    state.online.jobs.close();
    let ids = [
        TrackId::from_parts("qq", "003ABCD1234567").unwrap(),
        TrackId::from_parts("kugou", "0123456789abcdef0123456789abcdef").unwrap(),
    ];

    services
        .queue()
        .queue_tracks(
            ids.into_iter().map(track).collect(),
            Some(NcmAccountIdentity {
                user_id: Some(99),
                revision: 2,
            }),
            QueueAction::Append,
        )
        .unwrap()
        .result()
        .await
        .unwrap();

    let rows = services.queue().entries().unwrap().result().await.unwrap();
    assert_eq!(rows.len(), ids.len());
    for (row, id) in rows.iter().zip(ids) {
        let QueueEntrySource::OnlinePending { online } = &row.source else {
            panic!("anonymous append must retain a typed pending provider identity");
        };
        assert_eq!(online.track_id, id);
        assert_eq!(online.user_id, None);
        assert_eq!(online.metadata, ProviderTrackMetadata::for_track(id));
    }
    drop(services);
    finish(state, directory).await;
}

#[tokio::test]
async fn stale_ncm_identity_is_rejected_without_mutating_the_queue() {
    let (state, directory) = playback_test_state("stale-ncm-queue-identity");
    let services = AppServices::from_state(&state);
    state
        .app_db
        .replace_queue_entries("active", &["existing.flac".into()])
        .unwrap();
    let before = state.app_db.list_queue_entries("active").unwrap();

    let result = services
        .queue()
        .queue_tracks(
            vec![track(TrackId::Ncm(42))],
            Some(NcmAccountIdentity {
                user_id: None,
                revision: 1,
            }),
            QueueAction::Append,
        )
        .unwrap()
        .result()
        .await;

    assert!(matches!(result, Err(AppError::Conflict(_))));
    let after = services.queue().entries().unwrap().result().await.unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].entry_id, before[0].entry_id);
    assert_eq!(after[0].source, before[0].source);
    drop(services);
    finish(state, directory).await;
}

#[tokio::test]
async fn ncm_account_change_after_admission_blocks_the_final_queue_commit() {
    let (state, directory) = playback_test_state("ncm-queue-commit-account-barrier");
    let services = AppServices::from_state(&state);
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (release, release_rx) = mpsc::channel();
    let blocker = state
        .control
        .submit(move || {
            entered.send(()).unwrap();
            release_rx.recv().unwrap();
            Ok(())
        })
        .unwrap();
    entered_rx.await.unwrap();

    // queue_tracks enqueues admission before returning. The account change is
    // already behind it in FIFO order before any final commit can be submitted.
    let pending = services
        .queue()
        .queue_tracks(
            vec![track(TrackId::Ncm(42))],
            Some(NcmAccountIdentity {
                user_id: None,
                revision: 0,
            }),
            QueueAction::Append,
        )
        .unwrap();
    let changing = state.clone();
    let changed = state
        .control
        .submit(move || {
            changing
                .online
                .account_revision
                .fetch_add(1, Ordering::AcqRel);
            Ok(())
        })
        .unwrap();
    release.send(()).unwrap();
    blocker.result().await.unwrap();
    changed.result().await.unwrap();

    assert!(matches!(pending.result().await, Err(AppError::Conflict(_))));
    assert!(
        services
            .queue()
            .entries()
            .unwrap()
            .result()
            .await
            .unwrap()
            .is_empty()
    );
    drop(services);
    finish(state, directory).await;
}
