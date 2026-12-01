use super::*;

#[test]
fn local_playlists_prepend_remove_and_cascade_deleted_media() {
    let db = AppDatabase::in_memory().unwrap();
    let media_a = db.record_media_stub("D:/music/a.flac").unwrap();
    let media_b = db.record_media_stub("D:/music/b.flac").unwrap();
    let media_c = db.record_media_stub("D:/music/c.flac").unwrap();
    let playlist = db.create_local_playlist("Road", Some("drive")).unwrap();

    assert_eq!(
        db.add_media_to_local_playlist(&playlist.playlist_id, &[media_a.clone(), media_b.clone()])
            .unwrap(),
        2
    );
    assert_eq!(
        db.add_media_to_local_playlist(&playlist.playlist_id, std::slice::from_ref(&media_c))
            .unwrap(),
        1
    );
    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .items
            .iter()
            .map(|item| item.media_id.as_str())
            .collect::<Vec<_>>(),
        vec![media_c.as_str(), media_a.as_str(), media_b.as_str()]
    );
    assert_eq!(detail.playlist.track_count, 3);

    assert_eq!(
        db.remove_media_from_local_playlist(&playlist.playlist_id, std::slice::from_ref(&media_a))
            .unwrap(),
        1
    );
    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .items
            .iter()
            .map(|item| item.media_id.as_str())
            .collect::<Vec<_>>(),
        vec![media_c.as_str(), media_b.as_str()]
    );

    assert_eq!(
        db.delete_media_items(std::slice::from_ref(&media_c))
            .unwrap(),
        1
    );
    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .items
            .iter()
            .map(|item| item.media_id.as_str())
            .collect::<Vec<_>>(),
        vec![media_b.as_str()]
    );
    assert_eq!(detail.playlist.track_count, 1);
}

#[test]
fn local_playlist_batch_add_filters_invalid_ids_across_lookup_chunks() {
    let db = AppDatabase::in_memory().unwrap();
    let media_ids = (0..505)
        .map(|index| {
            db.record_media_stub(&format!("D:/music/batch-{}.flac", index))
                .unwrap()
        })
        .collect::<Vec<_>>();
    let playlist = db.create_local_playlist("Batch", None).unwrap();

    assert_eq!(
        db.add_media_to_local_playlist(&playlist.playlist_id, &[media_ids[0].clone()])
            .unwrap(),
        1
    );

    let mut requested = media_ids.clone();
    requested.push(media_ids[1].clone());
    requested.push("missing-media-id".to_string());
    requested.push("   ".to_string());

    assert_eq!(
        db.add_media_to_local_playlist(&playlist.playlist_id, &requested)
            .unwrap(),
        504
    );

    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.playlist.track_count, 505);
    assert_eq!(
        detail
            .items
            .iter()
            .map(|item| item.media_id.as_str())
            .collect::<Vec<_>>(),
        media_ids[1..]
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(media_ids[0].as_str()))
            .collect::<Vec<_>>()
    );
}
