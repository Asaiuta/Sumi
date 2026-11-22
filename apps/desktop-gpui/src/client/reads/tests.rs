use super::*;
use lyne_app::application::{AppOptions, AppRuntime};

fn queue_record(entry_id: i64, order_index: i64) -> lyne_app::app_database::QueueEntryRecord {
    lyne_app::app_database::QueueEntryRecord {
        track_id: None,
        online_user_id: None,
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

fn queue_projection(entries: &[(u64, i64)]) -> Vec<Arc<QueueEntry>> {
    entries
        .iter()
        .map(|(entry_id, order_index)| {
            Arc::new(QueueEntry {
                external_artwork_url: None,
                entry_id: *entry_id,
                order_index: *order_index,
                source_path: format!("track-{entry_id}.flac"),
                status: "queued".into(),
                title: None,
                artist: None,
                album: None,
                media_id: None,
                duration_secs: None,
            })
        })
        .collect()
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
        std::env::temp_dir().join(format!("lyne-lyric-projection-{}", rand::random::<u64>()));
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let client = Client::connect(services).unwrap();
    let reads = &client.reads;
    let request = reads.0.track.lock().unwrap().clone();
    reads.account_changed();
    assert!(request.cancel.is_cancelled());
    let replaced = reads.0.track.lock().unwrap().clone();
    assert_eq!(replaced.identity, request.identity);
    assert_eq!(replaced.generation, request.generation + 1);
    assert!(
        !reads.publish_current(&request.identity, request.generation, None, || panic!(
            "stale publication"
        ))
    );
    assert!(reads.publish_current(&replaced.identity, replaced.generation, None, || {}));
    // A tag write keeps the same media ID and can keep has_cover_art=true;
    // these edits must still retire the old artwork/lyrics publication token.
    reads.tags_changed();
    assert!(replaced.cancel.is_cancelled());
    let edited = reads.0.track.lock().unwrap().clone();
    assert_eq!(edited.identity, replaced.identity);
    assert_eq!(edited.generation, replaced.generation + 1);
    assert!(
        !reads.publish_current(&replaced.identity, replaced.generation, None, || panic!(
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
        !reads.publish_current(&closed.identity, closed.generation, None, || panic!(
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
        std::env::temp_dir().join(format!("lyne-lyric-refresh-{}", rand::random::<u64>()));
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let client = Client::connect(services).unwrap();
    let reads = &client.reads;
    let original = reads.0.track.lock().unwrap().clone();
    let artwork = client.artwork.lock().unwrap().clone();
    reads.lyrics_changed(Some(vec!["D:/Lyrics".into()]));
    let next = reads.0.track.lock().unwrap().clone();
    assert!(original.cancel.is_cancelled());
    assert_eq!(next.generation, original.generation);
    assert_eq!(next.lyric_revision, original.lyric_revision + 1);
    assert!(!reads.publish_current(
        &original.identity,
        original.generation,
        Some(original.lyric_revision),
        || panic!("stale lyrics or error")
    ));
    assert!(reads.publish_current(&original.identity, original.generation, None, || {}));
    assert_eq!(client.artwork.lock().unwrap().revision, artwork.revision);
    assert!(Arc::ptr_eq(
        &client.artwork.lock().unwrap().bytes,
        &artwork.bytes
    ));
    // Identical configuration is a no-op; explicit refresh always retires the lyric token.
    reads.lyrics_changed(Some(vec!["D:/Lyrics".into()]));
    assert!(!next.cancel.is_cancelled());
    client.refresh_lyrics();
    assert!(next.cancel.is_cancelled());
    assert_eq!(client.artwork.lock().unwrap().revision, artwork.revision);
    client.shutdown().unwrap();
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}
