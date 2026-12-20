use super::*;
use sumi_application::app_database::{
    QueueEntrySource, QueueEntryStatus, QueueOnlineIdentity, QueueSourceAccess,
};
use sumi_application::application::{AppOptions, AppRuntime};
use sumi_application::track_metadata::ProviderTrackMetadata;

fn queue_record(
    entry_id: i64,
    order_index: i64,
) -> sumi_application::app_database::QueueEntryRecord {
    sumi_application::app_database::QueueEntryRecord {
        source: QueueEntrySource::Path {
            path: format!("track-{entry_id}.flac"),
            access: QueueSourceAccess::Public,
            online: None,
        },
        queue_id: "active".into(),
        entry_id,
        position_index: order_index,
        shuffle_index: None,
        media_id: None,
        status: QueueEntryStatus::Queued,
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

fn queue_projection(entries: &[(i64, i64)]) -> Vec<Arc<QueueEntryRecord>> {
    entries
        .iter()
        .map(|(entry_id, order_index)| Arc::new(queue_record(*entry_id, *order_index)))
        .collect()
}

#[gpui_kit::test]
fn hidden_views_release_previous_projections_after_queue_exit(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::AppContext;
    let directory =
        std::env::temp_dir().join(format!("sumi-projection-release-{}", rand::random::<u64>()));
    let (mut owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let client = Arc::new(Client::new(services).unwrap());
    // Freeze background publications so all strong references are under test control.
    client.shutdown().unwrap();
    owner.request_shutdown();
    owner.shutdown().unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::menu::init(cx);
        let preferences = crate::preferences::Preferences::default();
        crate::preferences::fonts::apply(&preferences.fonts, cx);
        cx.set_global(preferences);
    });
    client.state.update_catalog(|catalog| {
        catalog.queue = Arc::new(queue_projection(&[(1, 0), (2, 1)]));
        catalog.collections = Default::default();
    });
    let snapshot = client.state.snapshot();
    let root = Arc::downgrade(&snapshot);
    let rows = Arc::downgrade(&snapshot.catalog.queue);
    let index = Arc::downgrade(&snapshot.catalog.collections);
    drop(snapshot);
    let grid = cx.new(|cx| crate::collections::CollectionsView::new(client.clone(), cx));
    grid.update(cx, |view, cx| {
        view.activate(true, cx);
        view.configure(crate::navigation::Route::Albums, cx);
        view.activate(false, cx);
    });
    let queue = cx.new(|cx| crate::queue::QueueView::new(client.clone(), cx));
    let root_window =
        cx.add_window(|window, cx| gpui_kit::base::Root::new(queue.clone(), window, cx));
    let show = |cx: &mut gpui_kit::TestAppContext, open| {
        queue.update(cx, |view, cx| view.configure(open, false, 0, cx));
        root_window
            .update(cx, |_, window, _| window.refresh())
            .unwrap();
        cx.run_until_parked();
    };
    show(cx, true);
    cx.executor().advance_clock(Duration::from_millis(250));
    show(cx, true);
    show(cx, false);
    client.state.update_catalog(|catalog| {
        catalog.queue = Default::default();
        catalog.collections = Default::default();
    });
    assert!(root.upgrade().is_none());
    assert!(index.upgrade().is_none());
    assert!(
        rows.upgrade().is_some(),
        "outgoing panel still paints its rows"
    );
    cx.executor().advance_clock(Duration::from_millis(250));
    show(cx, false);
    assert!(rows.upgrade().is_none());
    show(cx, true);
    let _ = std::fs::remove_dir_all(directory);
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
        entry.source = QueueEntrySource::Path {
            path: "same-track.flac".into(),
            access: QueueSourceAccess::Public,
            online: Some(QueueOnlineIdentity {
                track_id,
                user_id: None,
                metadata: ProviderTrackMetadata::for_track(track_id),
                display: Default::default(),
            }),
        };
        entry
    };
    let entries = merge_queue_entries(
        &[],
        vec![
            record(i64::MAX, 4, Some(-3), sumi_application::TrackId::Ncm(42)),
            record(
                i64::MIN,
                7,
                None,
                sumi_application::TrackId::Qq(*b"001qvvgF38HVc4"),
            ),
        ],
    );
    assert_eq!(entries.len(), 2);
    assert_eq!(super::queue_order_index(&entries[0]), -3);
    assert_eq!(super::queue_order_index(&entries[1]), 7);
    assert_eq!(
        entries[0].track_id(),
        Some(sumi_application::TrackId::Ncm(42))
    );
    assert_eq!(
        entries[1].track_id(),
        Some(sumi_application::TrackId::Qq(*b"001qvvgF38HVc4"))
    );
}

#[test]
fn metadata_request_replacement_cancels_only_the_obsolete_generation() {
    let mut request = MetadataRequest::default();
    let previous = request.lyrics.clone();
    request.replace(TrackIdentity {
        path: Some("first.flac".into()),
        ..Default::default()
    });
    assert!(previous.is_cancelled());
    assert!(!request.lyrics.is_cancelled());
    assert_eq!(request.generation, 1);
    let current = request.lyrics.clone();
    request.replace(TrackIdentity {
        path: Some("second.flac".into()),
        ..Default::default()
    });
    assert!(current.is_cancelled());
    assert!(!request.lyrics.is_cancelled());
    assert_eq!(request.generation, 2);
}

#[test]
fn artwork_url_refresh_does_not_invalidate_lyrics() {
    let mut request = MetadataRequest::default();
    request.replace(TrackIdentity {
        path: Some("https://media.example.test/song.mp3".into()),
        ..Default::default()
    });
    let generation = request.generation;
    let lyric_revision = request.lyric_revision;
    let lyrics = request.lyrics.clone();

    request.replace_artwork_url(Some("https://p1.music.126.net/first.jpg".into()));
    let first_artwork_revision = request.artwork_revision;
    request.replace_artwork_url(Some("https://p1.music.126.net/second.jpg".into()));

    assert_eq!(request.generation, generation);
    assert_eq!(request.lyric_revision, lyric_revision);
    assert_eq!(request.artwork_revision, first_artwork_revision + 1);
    assert!(!lyrics.is_cancelled());
}

#[test]
fn account_change_keeps_independent_assets_and_shutdown_prevents_new_metadata_work() {
    let directory =
        std::env::temp_dir().join(format!("sumi-lyric-projection-{}", rand::random::<u64>()));
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let client = Client::new(services).unwrap();
    let reads = &client.reads;
    let request = reads.0.track.lock().unwrap().clone();
    client
        .state
        .update_track_if(
            |_| true,
            |lyrics, artwork| {
                artwork.bytes = vec![1, 2, 3].into();
                lyrics.source = Some("embedded".into());
                lyrics.revision += 1;
            },
        )
        .expect("unconditional projection update");
    let assets = client.state.snapshot();
    client
        .services
        .accounts()
        .save(sumi_application::app_database::NcmAccountUpsert {
            user_id: 7,
            cookie: "local-fixture".into(),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    reads.account_changed();
    assert!(!request.lyrics.is_cancelled());
    let replaced = reads.0.track.lock().unwrap().clone();
    assert_eq!(replaced.identity, request.identity);
    assert_eq!(replaced.generation, request.generation);
    let retained = client.state.snapshot();
    assert!(Arc::ptr_eq(&assets.artwork, &retained.artwork));
    assert!(Arc::ptr_eq(&assets.lyrics, &retained.lyrics));
    assert!(reads.publish_current(&request.identity, request.generation, None, None, |_, _| {}));
    assert!(reads.publish_current(
        &replaced.identity,
        replaced.generation,
        None,
        None,
        |_, _| {}
    ));
    // A tag write keeps the same media ID and can keep has_cover_art=true;
    // these edits must still retire the old artwork/lyrics publication token.
    reads.tags_changed();
    assert!(replaced.lyrics.is_cancelled());
    let edited = reads.0.track.lock().unwrap().clone();
    assert_eq!(edited.identity, replaced.identity);
    assert_eq!(edited.generation, replaced.generation + 1);
    assert!(!reads.publish_current(
        &replaced.identity,
        replaced.generation,
        None,
        None,
        |_, _| panic!("old tags")
    ));
    reads.shutdown();
    assert!(replaced.lyrics.is_cancelled());
    reads.account_changed();
    reads.playback_changed();
    let closed = reads.0.track.lock().unwrap().clone();
    assert_eq!(closed.generation, edited.generation);
    assert!(closed.lyrics.is_cancelled());
    assert!(!reads.publish_current(
        &closed.identity,
        closed.generation,
        None,
        None,
        |_, _| panic!("publication after shutdown")
    ));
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
    assert!(original.lyrics.is_cancelled());
    assert_eq!(next.generation, original.generation);
    assert_eq!(next.lyric_revision, original.lyric_revision + 1);
    assert!(!reads.publish_current(
        &original.identity,
        original.generation,
        Some(original.lyric_revision),
        None,
        |_, _| panic!("stale lyrics or error")
    ));
    assert!(reads.publish_current(
        &original.identity,
        original.generation,
        None,
        None,
        |_, _| {}
    ));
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
    assert!(!next.lyrics.is_cancelled());
    client.refresh_lyrics();
    assert!(next.lyrics.is_cancelled());
    assert_eq!(
        client.state.snapshot().artwork.clone().revision,
        artwork.revision
    );
    client.shutdown().unwrap();
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn seek_completion_retains_the_latest_request_and_explicit_failure() {
    let directory =
        std::env::temp_dir().join(format!("sumi-seek-completion-{}", rand::random::<u64>()));
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let client = Client::new(services).unwrap();

    client.reads.seek_completed(8, false);
    assert_eq!(
        client.seek_completion(),
        Some(SeekCompletion {
            request: 8,
            succeeded: false,
        })
    );

    client.reads.seek_completed(7, true);
    assert_eq!(
        client.seek_completion(),
        Some(SeekCompletion {
            request: 8,
            succeeded: false,
        })
    );

    client.reads.seek_completed(9, true);
    assert_eq!(
        client.seek_completion(),
        Some(SeekCompletion {
            request: 9,
            succeeded: true,
        })
    );

    client.shutdown().unwrap();
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}
