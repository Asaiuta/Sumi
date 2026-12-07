use super::*;

#[test]
fn library_track_key_lookup_preserves_order_and_keeps_summaries_light() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let media_a = db.record_media_stub("D:/music/a.flac").unwrap();
    let media_b = db.record_media_stub("D:/music/b.flac").unwrap();
    let media_c = db.record_media_stub("D:/music/nested/c.flac").unwrap();
    add_library_membership(&db, root_id, &media_a);
    add_library_membership(&db, root_id, &media_b);
    add_library_membership(&db, root_id, &media_c);

    let summaries = catalog::tracks(&db).unwrap();
    let missing_media_id = "deadbeefcafebabe".to_string();

    let rows = db
        .source_paths_for_media_ids(&[
            media_b.clone(),
            missing_media_id,
            media_a.clone(),
            media_b.clone(),
        ])
        .unwrap();
    assert_eq!(
        rows,
        vec![
            (media_b.clone(), "D:/music/b.flac".to_string()),
            (media_a.clone(), "D:/music/a.flac".to_string()),
            (media_b.clone(), "D:/music/b.flac".to_string())
        ]
    );

    let folders = crate::library_catalog::summary::folders_for_tracks(&summaries);
    assert!(
        folders
            .iter()
            .any(|folder| folder.path == "D:/music" && folder.count == 2)
    );
    let serialized = serde_json::to_value(&summaries[0]).unwrap();
    assert!(serialized.get("folder_path").is_none());
    assert!(serialized.get("media_id").is_some());
}

#[test]
fn library_track_view_filters_sorts_paginates_and_returns_media_ids() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let media_a = db
        .record_external_media_metadata(
            "D:/music/root/a.flac",
            Some("Gamma"),
            Some("Ada"),
            Some("First"),
            Some(210.0),
            None,
        )
        .unwrap();
    let media_b = db
        .record_external_media_metadata(
            "D:/music/root/b.flac",
            Some("Alpha"),
            Some("Ada"),
            Some("First"),
            Some(120.0),
            None,
        )
        .unwrap();
    let media_c = db
        .record_external_media_metadata(
            "D:/music/other/c.flac",
            Some("Beta"),
            Some("Bea"),
            Some("Second"),
            Some(180.0),
            None,
        )
        .unwrap();
    add_library_membership(&db, root_id, &media_a);
    add_library_membership(&db, root_id, &media_b);
    add_library_membership(&db, root_id, &media_c);

    let view = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: vec!["ada".to_string()],
            folder_path: Some("D:/music/root".to_string()),
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Title,
                order: LibraryTrackViewSortOrder::Asc,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 1 }),
            include_media_ids: true,
        },
    )
    .unwrap();

    assert_eq!(view.library_total_count, 3);
    assert_eq!(view.total_count, 2);
    assert_eq!(view.rows.len(), 1);
    assert_eq!(view.rows[0].media_id, media_b);
    assert_eq!(
        view.media_ids.unwrap(),
        vec![media_b.clone(), media_a.clone()]
    );
    assert_eq!(view.folders.len(), 1);
    assert_eq!(view.folders[0].path, "D:/music/root");
    assert_eq!(view.folders[0].count, 2);

    let plain_page = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: vec!["  ".to_string()],
            folder_path: Some("  ".to_string()),
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Title,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 2 }),
            include_media_ids: false,
        },
    )
    .unwrap();
    assert_eq!(plain_page.library_total_count, 3);
    assert_eq!(plain_page.library_total_size_bytes, 0);
    assert_eq!(plain_page.total_count, 3);
    assert_eq!(plain_page.total_size_bytes, 0);
    assert_eq!(plain_page.rows.len(), 2);
    assert_eq!(plain_page.rows[0].media_id, media_b);
    assert_eq!(plain_page.rows[1].media_id, media_c);
    assert_eq!(plain_page.folders.len(), 2);
    assert_eq!(plain_page.folders[0].count, 1);
    assert_eq!(plain_page.folders[1].count, 2);
    assert!(plain_page.media_ids.is_none());
}

#[test]
fn plain_library_page_reuses_revision_summary_and_preserves_path_semantics() {
    let db = AppDatabase::in_memory().unwrap();
    let cue_root = db
        .upsert_library_root(
            None,
            "D:/library",
            LibraryRootSourceKind::Local,
            "Library",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let physical_root = db
        .upsert_library_root(
            None,
            "D:/backup",
            LibraryRootSourceKind::Local,
            "Backup",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();

    let physical_path = r"\\?\UNC\server\share\Album\disc.flac";
    let physical_id = db.record_media_stub(physical_path).unwrap();
    let cue_path = format!("{physical_path}::cue::page-aggregate:1");
    let cue_id = db.record_media_stub(&cue_path).unwrap();
    let media_paths = [
        (r"\\?\C:\Music\Rock\extended.flac", 200_i64),
        ("//?/UNC//server/share/Forward/unc.flac", 300),
        (r"\\server\share\Classic\unc.flac", 400),
        ("D:/music//nested///mixed.flac", 500),
        ("standalone.flac", 600),
    ];
    let media_ids = media_paths
        .iter()
        .map(|(path, _)| db.record_media_stub(path).unwrap())
        .collect::<Vec<_>>();

    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE media_items SET size_bytes = 1000 WHERE media_id = ?1",
            params![physical_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE media_items SET size_bytes = 17 WHERE media_id = ?1",
            params![cue_id],
        )
        .unwrap();
        for (media_id, (_, size_bytes)) in media_ids.iter().zip(media_paths) {
            conn.execute(
                "UPDATE media_items SET size_bytes = ?2 WHERE media_id = ?1",
                params![media_id, size_bytes],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO cue_sheets (cue_id, source_path, encoding, created_at, updated_at) VALUES ('page-aggregate', 'D:/library/disc.cue', 'utf-8', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO cue_tracks (media_id, cue_id, track_number, source_path, physical_media_id, start_tick, file_index) VALUES (?1, 'page-aggregate', 1, ?2, ?3, 0, 0)",
            params![cue_id, cue_path, physical_id],
        )
        .unwrap();
    }

    add_library_membership(&db, cue_root, &cue_id);
    add_library_membership(&db, physical_root, &physical_id);
    for media_id in &media_ids {
        add_library_membership(&db, cue_root, media_id);
    }

    let mapped_physical_id = db.record_media_stub("D:/mapped/physical-b.flac").unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE media_items SET size_bytes = 1500 WHERE media_id = ?1",
            params![mapped_physical_id],
        )
        .unwrap();

    let all_tracks = catalog::tracks(&db).unwrap();
    let expected_folders = crate::library_catalog::summary::folders_for_tracks(&all_tracks);
    let page = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 2, end: 4 }),
            include_media_ids: false,
        },
    )
    .unwrap();

    assert_eq!(page.library_total_count, all_tracks.len() as u64);
    assert_eq!(page.library_total_size_bytes, 3000);
    assert_eq!(page.total_count, all_tracks.len() as u64);
    assert_eq!(page.total_size_bytes, 3000);
    assert_eq!(page.rows.len(), 2);
    assert_eq!(
        page.rows
            .iter()
            .map(|track| track.track_key)
            .collect::<Vec<_>>(),
        all_tracks[2..4]
            .iter()
            .map(|track| track.track_key)
            .collect::<Vec<_>>()
    );

    let folder_projection = |folders: Vec<LibraryFolderSummaryRecord>| {
        let mut projection = folders
            .into_iter()
            .map(|folder| (folder.key, folder.path, folder.label, folder.count))
            .collect::<Vec<_>>();
        projection.sort();
        projection
    };
    assert_eq!(
        folder_projection(page.folders.clone()),
        folder_projection(expected_folders)
    );
    let unc_folder = page
        .folders
        .iter()
        .find(|folder| folder.path == "server/share/Album")
        .unwrap();
    assert_eq!(unc_folder.label, "Album");
    assert_eq!(unc_folder.count, 2);
    assert!(
        page.folders
            .iter()
            .any(|folder| folder.path == "D:/music//nested//" && folder.label == "nested")
    );
    assert!(
        page.folders
            .iter()
            .any(|folder| folder.path.is_empty() && folder.label.is_empty())
    );

    let first_cached_summary = std::sync::Arc::clone(
        db.library_summary_cache
            .lock()
            .unwrap()
            .as_ref()
            .expect("summary cached after first ranged page"),
    );
    let second_page = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 4, end: 6 }),
            include_media_ids: false,
        },
    )
    .unwrap();
    assert_eq!(second_page.rows.len(), 2);
    let same_revision_summary = std::sync::Arc::clone(
        db.library_summary_cache
            .lock()
            .unwrap()
            .as_ref()
            .expect("summary remains cached for unchanged catalog"),
    );
    assert!(std::sync::Arc::ptr_eq(
        &first_cached_summary,
        &same_revision_summary
    ));

    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE cue_tracks SET source_path = ?2 WHERE media_id = ?1",
            params![cue_id, "D:/mapping/disc.cue::cue::page-aggregate:1"],
        )
        .unwrap();
    }
    let after_cue_path_change = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 1 }),
            include_media_ids: false,
        },
    )
    .unwrap();
    assert_eq!(after_cue_path_change.library_total_size_bytes, 3000);
    let after_cue_path_cache =
        std::sync::Arc::clone(db.library_summary_cache.lock().unwrap().as_ref().unwrap());
    assert!(!std::sync::Arc::ptr_eq(
        &same_revision_summary,
        &after_cue_path_cache
    ));

    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE cue_tracks SET physical_media_id = ?2 WHERE media_id = ?1",
            params![cue_id, mapped_physical_id],
        )
        .unwrap();
    let after_mapping_change = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 1 }),
            include_media_ids: false,
        },
    )
    .unwrap();
    assert_eq!(after_mapping_change.library_total_size_bytes, 4500);
    let after_mapping_cache =
        std::sync::Arc::clone(db.library_summary_cache.lock().unwrap().as_ref().unwrap());
    assert!(!std::sync::Arc::ptr_eq(
        &after_cue_path_cache,
        &after_mapping_cache
    ));

    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE media_items SET size_bytes = 700 WHERE media_id = ?1",
            params![media_ids[4]],
        )
        .unwrap();
    let after_media_change = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 1 }),
            include_media_ids: false,
        },
    )
    .unwrap();
    assert_eq!(after_media_change.library_total_size_bytes, 4600);
    let after_media_cache =
        std::sync::Arc::clone(db.library_summary_cache.lock().unwrap().as_ref().unwrap());
    assert!(!std::sync::Arc::ptr_eq(
        &after_mapping_cache,
        &after_media_cache
    ));

    add_library_membership(&db, cue_root, &mapped_physical_id);
    let after_membership_change = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 1 }),
            include_media_ids: false,
        },
    )
    .unwrap();
    assert_eq!(after_membership_change.library_total_count, 7);
    assert_eq!(after_membership_change.library_total_size_bytes, 4600);
    let after_membership_cache =
        std::sync::Arc::clone(db.library_summary_cache.lock().unwrap().as_ref().unwrap());
    assert!(!std::sync::Arc::ptr_eq(
        &after_media_cache,
        &after_membership_cache
    ));
}

#[test]
fn concurrent_membership_changes_never_return_stale_page_summaries() {
    let db = Arc::new(AppDatabase::in_memory().unwrap());
    let root_id = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let first = db.record_media_stub("D:/music/first.flac").unwrap();
    let second = db.record_media_stub("D:/music/second.flac").unwrap();
    add_library_membership(&db, root_id, &first);

    let barrier = Arc::new(std::sync::Barrier::new(2));
    let writer_db = Arc::clone(&db);
    let writer_barrier = Arc::clone(&barrier);
    let writer = std::thread::spawn(move || {
        writer_barrier.wait();
        for _ in 0..100 {
            let conn = writer_db.conn.lock().unwrap();
            conn.execute(
                "INSERT OR IGNORE INTO library_root_memberships (root_id, media_id, created_at, updated_at) VALUES (?1, ?2, 1, 1)",
                params![root_id, second],
            )
            .unwrap();
            conn.execute(
                "DELETE FROM library_root_memberships WHERE root_id = ?1 AND media_id = ?2",
                params![root_id, second],
            )
            .unwrap();
        }
    });

    barrier.wait();
    for _ in 0..100 {
        let view = catalog::view(
            &db,
            LibraryTrackViewQuery {
                queries: Vec::new(),
                folder_path: None,
                sort: LibraryTrackViewSort {
                    field: LibraryTrackViewSortField::Default,
                    order: LibraryTrackViewSortOrder::Default,
                },
                range: Some(LibraryTrackViewRange { start: 0, end: 10 }),
                include_media_ids: false,
            },
        )
        .unwrap();
        assert_eq!(view.total_count as usize, view.rows.len());
        assert!(matches!(view.total_count, 1 | 2));
        assert_eq!(
            view.folders.iter().map(|folder| folder.count).sum::<u64>(),
            view.total_count
        );
    }
    writer.join().unwrap();
}

#[test]
fn library_track_groups_split_artists_and_return_selected_rows() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let media_a = db
        .record_external_media_metadata(
            "D:/music/root/a.flac",
            Some("Gamma"),
            Some("Ada, Bea"),
            Some("First"),
            Some(210.0),
            None,
        )
        .unwrap();
    let media_b = db
        .record_external_media_metadata(
            "D:/music/root/b.flac",
            Some("Alpha"),
            Some("Ada"),
            None,
            Some(120.0),
            None,
        )
        .unwrap();
    let media_c = db
        .record_external_media_metadata(
            "D:/music/other/c.flac",
            Some("Beta"),
            None,
            Some("Second"),
            Some(180.0),
            None,
        )
        .unwrap();
    add_library_membership(&db, root_id, &media_a);
    add_library_membership(&db, root_id, &media_b);
    add_library_membership(&db, root_id, &media_c);

    let artists = catalog::groups(
        &db,
        LibraryTrackGroupsQuery {
            kind: LibraryTrackGroupKind::Artists,
            queries: vec![],
            folder_path: Some("D:/music/root".to_string()),
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Title,
                order: LibraryTrackViewSortOrder::Asc,
            },
            selected_group_key: Some("Bea".to_string()),
        },
    )
    .unwrap();

    assert_eq!(artists.total_count, 2);
    assert!(
        artists
            .groups
            .iter()
            .any(|group| group.key == "Ada" && group.count == 2)
    );
    assert!(
        artists
            .groups
            .iter()
            .any(|group| group.key == "Bea" && group.count == 1)
    );
    assert_eq!(artists.selected_group_key.as_deref(), Some("Bea"));
    assert_eq!(artists.rows.len(), 1);
    assert_eq!(artists.rows[0].media_id, media_a);

    let albums = catalog::groups(
        &db,
        LibraryTrackGroupsQuery {
            kind: LibraryTrackGroupKind::Albums,
            queries: vec![],
            folder_path: Some("D:/music/root".to_string()),
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Title,
                order: LibraryTrackViewSortOrder::Asc,
            },
            selected_group_key: Some("__unknown_album".to_string()),
        },
    )
    .unwrap();

    assert!(
        albums
            .groups
            .iter()
            .any(|group| group.key == "__unknown_album" && group.label.is_none())
    );
    assert_eq!(
        albums.selected_group_key.as_deref(),
        Some("__unknown_album")
    );
    assert_eq!(albums.rows.len(), 1);
    assert_eq!(albums.rows[0].title.as_deref(), Some("Alpha"));
}

#[test]
fn library_queries_are_empty_without_root_memberships() {
    let db = AppDatabase::in_memory().unwrap();
    let local_media = db.record_media_stub("D:/music/orphan.flac").unwrap();
    let remote_media = db
        .record_external_media_metadata(
            "https://stream.example.test/orphan.flac",
            Some("Remote orphan"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let local_track_key = {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT rowid FROM media_items WHERE media_id = ?1",
            params![local_media],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };

    assert_eq!(db.list_media_items().unwrap().len(), 2);
    assert_eq!(db.library_summary_stats().unwrap().total_count, 0);
    let empty_page = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 10 }),
            include_media_ids: false,
        },
    )
    .unwrap();
    assert_eq!(empty_page.total_count, 0);
    assert_eq!(empty_page.total_size_bytes, 0);
    assert!(empty_page.folders.is_empty());
    assert!(empty_page.rows.is_empty());
    assert!(catalog::tracks(&db).unwrap().is_empty());
    assert!(db.library_track_detail(local_track_key).unwrap().is_none());
    assert!(
        db.media_id_for_track_key(local_track_key)
            .unwrap()
            .is_none()
    );
    assert!(
        db.source_paths_for_media_ids(&[local_media, remote_media])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn library_summary_stats_counts_visible_cue_tracks_once_per_physical_asset() {
    let db = AppDatabase::in_memory().unwrap();
    let root_with_cue = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let root_cue_only = db
        .upsert_library_root(
            None,
            "D:/archive",
            LibraryRootSourceKind::Local,
            "Archive",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let root_physical_only = db
        .upsert_library_root(
            None,
            "D:/backup",
            LibraryRootSourceKind::Local,
            "Backup",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let physical = db.record_media_stub("D:/music/album.flac").unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE media_items SET size_bytes = 1000, duration_secs = 120, sample_rate = 44100 WHERE media_id = ?1",
            params![physical],
        )
        .unwrap();
    }
    let cue_id = "cue-summary";
    let cue_track_1 = format!("D:/music/album.flac#cue={cue_id}&track=1");
    let cue_track_2 = format!("D:/music/album.flac#cue={cue_id}&track=2");
    let media_1 = crate::app_database::media_id_for_path(&cue_track_1);
    let media_2 = crate::app_database::media_id_for_path(&cue_track_2);
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO cue_sheets (cue_id, source_path, encoding, created_at, updated_at) VALUES (?1, ?2, 'utf-8', 1, 1)",
            params![cue_id, "D:/music/album.cue"],
        )
        .unwrap();
        for (media_id, source_path, number) in [
            (&media_1, &cue_track_1, 1_i64),
            (&media_2, &cue_track_2, 2_i64),
        ] {
            conn.execute(
                "INSERT INTO media_items (media_id, source_path, source_kind, added_at, updated_at, size_bytes) VALUES (?1, ?2, 'local', 1, 1, NULL)",
                params![media_id, source_path],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cue_tracks (media_id, cue_id, track_number, source_path, physical_media_id, start_tick, file_index, title) VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, ?6)",
                params![media_id, cue_id, number, source_path, physical, format!("Track {number}")],
            )
            .unwrap();
        }
    }
    let regular = db.record_media_stub("D:/music/bonus.wav").unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE media_items SET size_bytes = 500 WHERE media_id = ?1",
            params![regular],
        )
        .unwrap();

    add_library_membership(&db, root_with_cue, &physical);
    add_library_membership(&db, root_with_cue, &media_1);
    add_library_membership(&db, root_cue_only, &media_2);
    add_library_membership(&db, root_with_cue, &regular);
    let same_root_stats = db.library_summary_stats().unwrap();
    assert_eq!(same_root_stats.total_count, 3);
    assert_eq!(same_root_stats.total_size_bytes, 1500);

    add_library_membership(&db, root_physical_only, &physical);
    let cross_root_stats = db.library_summary_stats().unwrap();
    assert_eq!(cross_root_stats.total_count, 4);
    assert_eq!(cross_root_stats.total_size_bytes, 1500);

    let view = catalog::view(
        &db,
        LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 10 }),
            include_media_ids: false,
        },
    )
    .unwrap();
    assert_eq!(view.library_total_count, cross_root_stats.total_count);
    assert_eq!(
        view.library_total_size_bytes,
        cross_root_stats.total_size_bytes
    );
    assert_eq!(view.total_count, 4);
    assert_eq!(view.total_size_bytes, 1500);
    assert_eq!(view.rows.len(), 4);
    assert_eq!(cross_root_stats.total_size_bytes, 1500);
}

#[test]
fn explicit_memberships_include_webdav_media_but_not_ncm_metadata() {
    let db = AppDatabase::in_memory().unwrap();
    let local_root = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let webdav_root = db
        .upsert_library_root(
            Some("primary"),
            "/albums",
            LibraryRootSourceKind::WebDav,
            "WebDAV",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let local_media = db.record_media_stub("D:/music/local.flac").unwrap();
    let webdav_media = db
        .record_external_media_metadata(
            "https://dav.example.test/music/albums/remote.flac",
            Some("WebDAV track"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let ncm_media = db
        .record_external_media_metadata(
            "https://music.example.test/song/42",
            Some("NCM track"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    db.record_online_track_source("https://music.example.test/song/42", TrackId::Ncm(42), None)
        .unwrap();
    add_library_membership(&db, local_root, &local_media);
    add_library_membership(&db, webdav_root, &webdav_media);

    let webdav_snapshot = db.load_library_scan_snapshot(webdav_root).unwrap();
    assert_eq!(
        webdav_snapshot
            .get("https://dav.example.test/music/albums/remote.flac")
            .map(|record| record.media_id.as_str()),
        Some(webdav_media.as_str())
    );

    let summaries = catalog::tracks(&db).unwrap();
    let ids = summaries
        .iter()
        .map(|track| track.media_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(summaries.len(), 2);
    assert!(ids.contains(&local_media.as_str()));
    assert!(ids.contains(&webdav_media.as_str()));
    assert!(!ids.contains(&ncm_media.as_str()));
}

#[test]
fn deleting_overlapping_root_preserves_shared_media_and_cleans_orphans() {
    let db = AppDatabase::in_memory().unwrap();
    let parent_root = db
        .upsert_library_root(
            None,
            "D:/Music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let child_root = db
        .upsert_library_root(
            None,
            "D:/Music/Album",
            LibraryRootSourceKind::Local,
            "Album",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let shared_media = db.record_media_stub("D:/Music/Album/shared.flac").unwrap();
    let orphaned_media = db
        .record_media_stub("D:/Music/Album/orphaned.flac")
        .unwrap();
    add_library_membership(&db, parent_root, &shared_media);
    add_library_membership(&db, child_root, &shared_media);
    add_library_membership(&db, child_root, &orphaned_media);
    assert_eq!(catalog::tracks(&db).unwrap().len(), 2);

    let child_delete = db.delete_library_root(child_root).unwrap().unwrap();
    assert_eq!(child_delete.cleanup.removed_media_count, 1);
    assert_eq!(
        db.source_path_for_media_id(&shared_media)
            .unwrap()
            .as_deref(),
        Some("D:/Music/Album/shared.flac")
    );
    assert!(
        db.source_path_for_media_id(&orphaned_media)
            .unwrap()
            .is_none()
    );
    let remaining_parent_memberships = {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM library_root_memberships WHERE root_id = ?1 AND media_id = ?2",
            params![parent_root, shared_media],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(remaining_parent_memberships, 1);

    let parent_delete = db.delete_library_root(parent_root).unwrap().unwrap();
    assert_eq!(parent_delete.cleanup.removed_media_count, 1);
    assert!(
        db.source_path_for_media_id(&shared_media)
            .unwrap()
            .is_none()
    );
}
