use super::{QueueAction, QueueTrack};
use crate::track_metadata::ProviderTrackMetadata;
use crate::{
    TrackId,
    app_database::QueueEntrySource,
    application::{
        AppError, AppServices, ncm::types::NcmAccountIdentity, state::AppState,
        test_support::playback_test_state,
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
