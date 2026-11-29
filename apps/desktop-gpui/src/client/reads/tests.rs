use super::*;
use sumi_app::application::{AppOptions, AppRuntime};

fn queue_record(entry_id: i64, order_index: i64) -> sumi_app::app_database::QueueEntryRecord {
    sumi_app::app_database::QueueEntryRecord {
        track_id: None,
        online_user_id: None,
        provider_metadata_json: None,
        queue_id: "active".into(),
        entry_id,
        position_index: order_index,
        shuffle_index: None,
        source_path: format!("track-{entry_id}.flac"),
        source_key: None,
        source_identity: "public".into(),
        media_id: None,
        status: "queued".into(),
        added_at_epoch_secs: 0,
        updated_at_epoch_secs: 0,
        title: None,
        artist: None,
        album: None,
        duration_secs: None,
        has_cover_art: false,
        external_artwork_url: None,
    }
}

fn queue_projection(entries: &[(i64, i64)]) -> Vec<Arc<QueueEntry>> {
    entries
        .iter()
        .map(|(entry_id, order_index)| {
            let mut entry = queue_record(*entry_id, *order_index);
            entry.source_path = format!("track-{entry_id}.flac");
            Arc::new(entry)
        })
        .collect()
}

#[test]
fn stale_queue_delta_cannot_replace_a_newer_projection() {
    let state = state::State::default();
    let base = state.snapshot();
    let stale_rows = merge_queue_entries(base.catalog.queue.as_slice(), vec![queue_record(2, 5)]);
    let newer_rows = Arc::new(queue_projection(&[(1, 0), (3, 5)]));

    assert!(state.publish_queue(&base, 8, Some(Arc::clone(&newer_rows))));
    assert!(!state.publish_queue(&base, 7, Some(stale_rows)));

    let current = state.snapshot();
    assert_eq!(current.queue_revision, Some(8));
    assert!(Arc::ptr_eq(&current.catalog.queue, &newer_rows));
}

#[test]
fn single_row_queue_delta_moves_only_the_changed_projection() {
    let current = queue_projection(&[(1, 0), (2, 10), (3, 20)]);
    let retained_first = Arc::clone(&current[0]);
    let retained_last = Arc::clone(&current[2]);

    let merged = merge_queue_entries(&current, vec![queue_record(3, 5)]);

    assert_eq!(
        merged
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>(),
        [1, 3, 2]
    );
    assert!(Arc::ptr_eq(&merged[0], &retained_first));
    assert!(Arc::ptr_eq(&merged[2], &current[1]));
    assert!(!Arc::ptr_eq(&merged[1], &retained_last));
}

#[test]
fn multi_row_queue_delta_inserts_in_order_and_reuses_retained_rows() {
    let current = queue_projection(&[(1, 0), (2, 10), (3, 20)]);
    let retained = Arc::clone(&current[1]);

    let merged = merge_queue_entries(&current, vec![queue_record(5, 15), queue_record(4, 5)]);

    assert_eq!(
        merged
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>(),
        [1, 4, 2, 5, 3]
    );
    assert!(Arc::ptr_eq(&merged[2], &retained));
}

#[test]
fn queue_projection_preserves_extreme_identity_and_duplicate_track_order() {
    let record = |entry_id, position_index, shuffle_index, track_id| {
        let mut entry = queue_record(entry_id, position_index);
        entry.shuffle_index = shuffle_index;
        entry.source_path = "same-track.flac".into();
        entry.track_id = Some(track_id);
        entry
    };
    let entries = merge_queue_entries(
        &[],
        vec![
            record(i64::MAX, 4, Some(-3), sumi_app::TrackId::Ncm(42)),
            record(i64::MIN, 7, None, sumi_app::TrackId::Qq(*b"001qvvgF38HVc4")),
        ],
    );
    let playback = Playback {
        current_queue_entry_id: Some(i64::MIN),
        ..Default::default()
    };

    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].order_index(), -3);
    assert_eq!(entries[1].order_index(), 7);
    assert!(entries[1].is_current(&playback));
    assert!(!entries[0].is_current(&playback));
    assert_eq!(entries[0].track_id, Some(sumi_app::TrackId::Ncm(42)));
    assert_eq!(
        entries[1].track_id,
        Some(sumi_app::TrackId::Qq(*b"001qvvgF38HVc4"))
    );
}

#[test]
fn metadata_request_replacement_cancels_only_the_obsolete_generation() {
    let mut request = MetadataRequest::default();
    let previous = request.cancel.clone();
    request.replace(TrackIdentity {
        path: Some("first.flac".into()),
        ..Default::default()
    });
    assert!(previous.is_cancelled());
    assert!(!request.cancel.is_cancelled());
    assert_eq!(request.generation, 1);
    let current = request.cancel.clone();
    request.replace(TrackIdentity {
        path: Some("second.flac".into()),
        ..Default::default()
    });
    assert!(current.is_cancelled());
    assert!(!request.cancel.is_cancelled());
    assert_eq!(request.generation, 2);
}

#[test]
fn account_change_invalidates_same_track_and_shutdown_prevents_new_metadata_work() {
    let directory =
        std::env::temp_dir().join(format!("sumi-lyric-projection-{}", rand::random::<u64>()));
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let client = Client::new(services).unwrap();
    let reads = &client.reads;
    let request = reads.0.track.lock().unwrap().clone();
    reads.account_changed();
    assert!(request.cancel.is_cancelled());
    let replaced = reads.0.track.lock().unwrap().clone();
    assert_eq!(replaced.identity, request.identity);
    assert_eq!(replaced.generation, request.generation + 1);
    assert!(
        !reads.publish_current(&request.identity, request.generation, None, |_| panic!(
            "stale publication"
        ))
    );
    assert!(reads.publish_current(&replaced.identity, replaced.generation, None, |_| {}));
    // A tag write keeps the same media ID and can keep has_cover_art=true;
    // these edits must still retire the old artwork/lyrics publication token.
    reads.tags_changed();
    assert!(replaced.cancel.is_cancelled());
    let edited = reads.0.track.lock().unwrap().clone();
    assert_eq!(edited.identity, replaced.identity);
    assert_eq!(edited.generation, replaced.generation + 1);
    assert!(
        !reads.publish_current(&replaced.identity, replaced.generation, None, |_| panic!(
            "old tags"
        ))
    );
    reads.shutdown();
    assert!(replaced.cancel.is_cancelled());
    reads.account_changed();
    reads.playback_changed();
    let closed = reads.0.track.lock().unwrap().clone();
    assert_eq!(closed.generation, edited.generation);
    assert!(closed.cancel.is_cancelled());
    assert!(
        !reads.publish_current(&closed.identity, closed.generation, None, |_| panic!(
            "publication after shutdown"
        ))
    );
    client.shutdown().unwrap();
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn repository_refresh_rejects_stale_lyrics_without_replacing_artwork() {
    let directory =
        std::env::temp_dir().join(format!("sumi-lyric-refresh-{}", rand::random::<u64>()));
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let client = Client::new(services).unwrap();
    let reads = &client.reads;
    let original = reads.0.track.lock().unwrap().clone();
    let artwork = client.state.snapshot().artwork.clone();
    reads.lyrics_changed(Some(vec!["D:/Lyrics".into()]));
    let next = reads.0.track.lock().unwrap().clone();
    assert!(original.cancel.is_cancelled());
    assert_eq!(next.generation, original.generation);
    assert_eq!(next.lyric_revision, original.lyric_revision + 1);
    assert!(!reads.publish_current(
        &original.identity,
        original.generation,
        Some(original.lyric_revision),
        |_| panic!("stale lyrics or error")
    ));
    assert!(reads.publish_current(&original.identity, original.generation, None, |_| {}));
    assert_eq!(
        client.state.snapshot().artwork.clone().revision,
        artwork.revision
    );
    assert!(Arc::ptr_eq(
        &client.state.snapshot().artwork.clone().bytes,
        &artwork.bytes
    ));
    // Identical configuration is a no-op; explicit refresh always retires the lyric token.
    reads.lyrics_changed(Some(vec!["D:/Lyrics".into()]));
    assert!(!next.cancel.is_cancelled());
    client.refresh_lyrics();
    assert!(next.cancel.is_cancelled());
    assert_eq!(
        client.state.snapshot().artwork.clone().revision,
        artwork.revision
    );
    client.shutdown().unwrap();
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}
