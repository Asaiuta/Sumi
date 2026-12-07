use crate::application::accounts::{NcmProfileSnapshot, read_profile_snapshot};
use crate::application::ncm::parsers::{
    filter_playlist_summaries, read_artist_tracks, read_daily_song_tracks,
    read_discover_album_cards, read_discover_artist_cards, read_discover_playlist_cards,
    read_discover_playlist_categories, read_discover_toplists, read_likelist_ids,
    read_newest_album_cards, read_page_has_more, read_personal_fm_tracks,
    read_personalized_playlist_cards, read_playlist_tracks, read_radar_playlist_card,
    read_recommend_resource_cards, read_search_playlists, read_search_tracks, read_song_detail,
    read_song_detail_tracks, read_song_url_rich, read_top_artist_cards, read_top_song_tracks,
    read_user_playlists,
};
use crate::application::ncm::types::{
    NcmArtistSummary, NcmPlaylistSummary, NcmTrackDetail, NcmTrackSummary,
};
use crate::application::online::quality::quality_fallback_ladder;
use serde_json::json;

#[test]
fn read_song_url_rich_extracts_playable_metadata() {
    let payload = json!({
        "data": [
            {
                "id": 42,
                "url": "https://m701.music.126.net/song.flac",
                "level": "lossless",
                "br": 999000,
                "size": 41_000_000,
                "fee": 1,
                "freeTrialInfo": null
            }
        ]
    });

    let info = read_song_url_rich(&payload).expect("data[0] present");
    assert_eq!(
        info.url.as_deref(),
        Some("https://m701.music.126.net/song.flac")
    );
    assert_eq!(info.level.as_deref(), Some("lossless"));
    assert_eq!(info.br, Some(999000));
    assert_eq!(info.size, Some(41_000_000));
    assert_eq!(info.fee, 1);
    assert!(!info.is_trial);
}

#[test]
fn read_song_url_rich_flags_trial_tracks() {
    let payload = json!({
        "data": [
            {
                "id": 7,
                "url": "https://m701.music.126.net/trial.mp3",
                "level": "standard",
                "fee": 1,
                "freeTrialInfo": { "start": 0, "end": 30 }
            }
        ]
    });

    let info = read_song_url_rich(&payload).expect("data[0] present");
    assert!(info.is_trial);
    assert_eq!(
        info.url.as_deref(),
        Some("https://m701.music.126.net/trial.mp3")
    );
}

#[test]
fn read_song_url_rich_handles_missing_url() {
    let payload = json!({ "data": [{ "id": 9, "url": null, "fee": 1 }] });
    let info = read_song_url_rich(&payload).expect("data[0] present");
    assert_eq!(info.url, None);
    assert_eq!(info.fee, 1);
    assert!(!info.is_trial);
}

#[test]
fn read_song_url_rich_returns_none_without_data() {
    assert_eq!(read_song_url_rich(&json!({ "data": [] })), None);
    assert_eq!(read_song_url_rich(&json!({})), None);
}

#[test]
fn quality_fallback_ladder_descends_from_requested() {
    assert_eq!(
        quality_fallback_ladder("lossless"),
        vec!["lossless", "exhigh", "higher", "standard"]
    );
    assert_eq!(quality_fallback_ladder("standard"), vec!["standard"]);
    // Tier matching is case-insensitive.
    assert_eq!(
        quality_fallback_ladder("EXHIGH"),
        vec!["exhigh", "higher", "standard"]
    );
}

#[test]
fn quality_fallback_ladder_unknown_tier_returns_full_ladder() {
    let ladder = quality_fallback_ladder("nonsense");
    assert_eq!(ladder.len(), 8);
    assert_eq!(ladder.first(), Some(&"jymaster"));
    assert_eq!(ladder.last(), Some(&"standard"));
}

#[test]
fn read_song_detail_prefers_matching_song_and_modern_fields() {
    let payload = json!({
        "songs": [
            {
                "id": 1,
                "name": "Wrong",
                "ar": [{ "name": "Wrong Artist" }],
                "al": { "id": 7, "name": "Wrong Album", "picUrl": "wrong.jpg" }
            },
            {
                "id": 42,
                "name": "Needle",
                "alia": ["Needle Alias"],
                "ar": [{ "id": 10, "name": "A" }, { "id": 11, "name": "B" }],
                "al": { "id": 420, "name": "Album", "picUrl": "cover.jpg" }
            }
        ]
    });

    assert_eq!(
        read_song_detail(&payload, 42),
        Some(NcmTrackDetail {
            title: Some("Needle".to_string()),
            alias: Some("Needle Alias".to_string()),
            artist: Some("A, B".to_string()),
            artists: vec![
                NcmArtistSummary {
                    id: 10,
                    name: "A".to_string(),
                },
                NcmArtistSummary {
                    id: 11,
                    name: "B".to_string(),
                },
            ],
            album: Some("Album".to_string()),
            album_id: Some(420),
            cover_url: Some("cover.jpg".to_string()),
        })
    );
}

#[test]
fn read_song_detail_supports_legacy_fields() {
    let payload = json!({
        "songs": [
            {
                "id": 42,
                "name": "Legacy",
                "transNames": ["Legacy Alias"],
                "artists": [{ "id": 99, "name": "Legacy Artist" }],
                "album": { "id": 421, "name": "Legacy Album" },
                "picUrl": "legacy.jpg"
            }
        ]
    });

    assert_eq!(
        read_song_detail(&payload, 42),
        Some(NcmTrackDetail {
            title: Some("Legacy".to_string()),
            alias: Some("Legacy Alias".to_string()),
            artist: Some("Legacy Artist".to_string()),
            artists: vec![NcmArtistSummary {
                id: 99,
                name: "Legacy Artist".to_string(),
            }],
            album: Some("Legacy Album".to_string()),
            album_id: Some(421),
            cover_url: Some("legacy.jpg".to_string()),
        })
    );
}

#[test]
fn read_profile_snapshot_supports_wrapped_login_status_shape() {
    let payload = json!({
        "data": {
            "account": { "id": 42, "userName": "fallback", "vipType": 10 },
            "profile": {
                "userId": 42,
                "nickname": "Ada",
                "avatarUrl": "https://example.test/a.jpg",
                "vipType": 11
            },
            "level": 8
        }
    });

    assert_eq!(
        read_profile_snapshot(&payload),
        Some(NcmProfileSnapshot {
            user_id: 42,
            nickname: Some("Ada".to_string()),
            avatar_url: Some("https://example.test/a.jpg".to_string()),
            vip_type: Some(11),
            level: Some(8),
        })
    );
}

#[test]
fn read_user_playlists_returns_sanitized_summaries() {
    let payload = json!({
        "playlist": [
            {
                "id": 1,
                "name": "Created",
                "userId": 42,
                "creator": { "userId": 42, "nickname": "Ada" },
                "coverImgUrl": "cover-a.jpg",
                "trackCount": 12,
                "playCount": 345,
                "description": "Created desc",
                "tags": ["rock", "night"],
                "createTime": 1710000000000i64,
                "updateTime": 1710000001000i64,
                "privacy": 0,
                "subscribed": false
            },
            {
                "id": 2,
                "name": "Collected",
                "userId": 7,
                "creator": { "userId": 7, "nickname": "Grace" },
                "coverImgUrl": "cover-b.jpg",
                "trackCount": 34,
                "subscribed": true
            }
        ]
    });

    let playlists = read_user_playlists(&payload);
    assert_eq!(playlists.len(), 2);
    assert_eq!(playlists[0].name, "Created");
    assert_eq!(playlists[0].user_id, Some(42));
    assert_eq!(playlists[0].play_count, Some(345.0));
    assert_eq!(playlists[0].description.as_deref(), Some("Created desc"));
    assert_eq!(
        playlists[0].tags,
        vec!["rock".to_string(), "night".to_string()]
    );
    assert_eq!(
        filter_playlist_summaries(playlists.clone(), 42, Some("collected-playlists")),
        vec![NcmPlaylistSummary {
            id: 2,
            name: "Collected".to_string(),
            user_id: Some(7),
            creator_id: Some(7),
            creator: Some("Grace".to_string()),
            cover_url: Some("cover-b.jpg".to_string()),
            track_count: Some(34),
            play_count: None,
            description: None,
            tags: Vec::new(),
            create_time: None,
            update_time: None,
            privacy: None,
            subscribed: true,
        }]
    );
    assert_eq!(
        filter_playlist_summaries(playlists, 42, Some("created-playlists")),
        Vec::<NcmPlaylistSummary>::new()
    );
}

#[test]
fn read_search_tracks_returns_stable_track_dto() {
    let payload = json!({
        "result": {
            "songs": [
                {
                    "id": 42,
                    "name": "Needle",
                    "ar": [{ "name": "A" }, { "name": "B" }],
                    "al": { "name": "Album", "picUrl": "cover.jpg" },
                    "dt": 180000,
                    "level": "lossless",
                    "fee": 1,
                    "mark": 1048576,
                    "originCoverType": 1,
                    "mv": 123
                },
                { "id": 43 }
            ]
        }
    });

    assert_eq!(
        read_search_tracks(&payload),
        vec![NcmTrackSummary {
            id: "ncm-song-42".to_string(),
            song_id: crate::TrackId::Ncm(42),
            source_path: "https://music.163.com/#/song?id=42".to_string(),
            title: Some("Needle".to_string()),
            artist: Some("A, B".to_string()),
            album: Some("Album".to_string()),
            duration_secs: Some(180.0),
            artwork_url: Some("cover.jpg".to_string()),
            size_bytes: None,
            quality_label: Some("Lossless".to_string()),
            privilege_tag: Some("VIP".to_string()),
            explicit: true,
            original_tag: Some("原".to_string()),
            mv_id: Some(123),
            is_cloud: false,
        }]
    );
}

#[test]
fn read_search_tracks_supports_alternate_cover_url_fields() {
    let payload = json!({
        "result": {
            "songs": [
                {
                    "id": 42,
                    "name": "Album Blur Cover",
                    "ar": [{ "name": "A" }],
                    "al": { "name": "Album", "blurPicUrl": "album-blur.jpg" }
                },
                {
                    "id": 43,
                    "name": "Top Level Cover",
                    "artists": [{ "name": "B" }],
                    "album": { "name": "Other Album" },
                    "coverUrl": "top-cover.jpg"
                }
            ]
        }
    });

    let tracks = read_search_tracks(&payload);
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].artwork_url.as_deref(), Some("album-blur.jpg"));
    assert_eq!(tracks[1].artwork_url.as_deref(), Some("top-cover.jpg"));
}

#[test]
fn search_cover_fallback_fills_missing_artwork_without_overwriting_existing() {
    let mut tracks = read_search_tracks(&json!({
        "result": {
            "songs": [
                {
                    "id": 42,
                    "name": "Missing Cover",
                    "ar": [{ "name": "A" }],
                    "al": { "name": "Album" }
                },
                {
                    "id": 43,
                    "name": "Existing Cover",
                    "ar": [{ "name": "B" }],
                    "al": { "name": "Album", "picUrl": "existing.jpg" }
                },
                {
                    "id": 44,
                    "name": "Still Missing",
                    "ar": [{ "name": "C" }],
                    "al": { "name": "Album" }
                }
            ]
        }
    }));
    let details = read_song_detail_tracks(&json!({
        "songs": [
            {
                "id": 42,
                "name": "Missing Cover",
                "ar": [{ "name": "A" }],
                "al": { "name": "Album", "picUrl": "detail.jpg" }
            },
            {
                "id": 43,
                "name": "Existing Cover",
                "ar": [{ "name": "B" }],
                "al": { "name": "Album", "picUrl": "should-not-overwrite.jpg" }
            }
        ]
    }));

    crate::application::ncm::search::merge_missing_search_track_artwork(&mut tracks, &details);

    assert_eq!(tracks[0].artwork_url.as_deref(), Some("detail.jpg"));
    assert_eq!(tracks[1].artwork_url.as_deref(), Some("existing.jpg"));
    assert_eq!(tracks[2].artwork_url, None);
}

#[test]
fn read_search_tracks_prefers_extended_quality_fields() {
    let payload = json!({
        "result": {
            "songs": [
                {
                    "id": 44,
                    "name": "Hi Res Needle",
                    "ar": [{ "name": "A" }],
                    "al": { "name": "Album" },
                    "dt": 120000,
                    "level": "lossless",
                    "hrMusic": { "br": 1920000 },
                    "sqMusic": { "br": 999000 }
                },
                {
                    "id": 45,
                    "name": "Privilege Needle",
                    "ar": [{ "name": "B" }],
                    "al": { "name": "Album" },
                    "dt": 120000,
                    "privilege": { "maxBrLevel": "hires", "plLevel": "lossless" },
                    "sq": { "br": 999000 }
                }
            ]
        }
    });

    let tracks = read_search_tracks(&payload);
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].quality_label.as_deref(), Some("Hi-Res"));
    assert_eq!(tracks[1].quality_label.as_deref(), Some("Hi-Res"));
}

#[test]
fn read_search_playlists_returns_sanitized_summaries() {
    let payload = json!({
        "result": {
            "playlists": [
                {
                    "id": 100,
                    "name": "Mix",
                    "userId": 42,
                    "creator": { "userId": 42, "nickname": "Ada" },
                    "coverImgUrl": "cover.jpg",
                    "trackCount": 12,
                    "description": "Search desc"
                },
                { "id": 101 }
            ]
        }
    });

    assert_eq!(
        read_search_playlists(&payload),
        vec![NcmPlaylistSummary {
            id: 100,
            name: "Mix".to_string(),
            user_id: Some(42),
            creator_id: Some(42),
            creator: Some("Ada".to_string()),
            cover_url: Some("cover.jpg".to_string()),
            track_count: Some(12),
            play_count: None,
            description: Some("Search desc".to_string()),
            tags: Vec::new(),
            create_time: None,
            update_time: None,
            privacy: None,
            subscribed: false,
        }]
    );
}

#[test]
fn read_playlist_tracks_supports_root_songs_and_legacy_fields() {
    let payload = json!({
        "songs": [
            {
                "id": 7,
                "name": "Legacy",
                "artists": [{ "name": "Legacy Artist" }],
                "album": { "name": "Legacy Album", "picUrl": "legacy.jpg" },
                "duration": 90000
            }
        ]
    });

    assert_eq!(
        read_playlist_tracks(&payload),
        vec![NcmTrackSummary {
            id: "ncm-song-7".to_string(),
            song_id: crate::TrackId::Ncm(7),
            source_path: "https://music.163.com/#/song?id=7".to_string(),
            title: Some("Legacy".to_string()),
            artist: Some("Legacy Artist".to_string()),
            album: Some("Legacy Album".to_string()),
            duration_secs: Some(90.0),
            artwork_url: Some("legacy.jpg".to_string()),
            size_bytes: None,
            quality_label: None,
            privilege_tag: None,
            explicit: false,
            original_tag: None,
            mv_id: None,
            is_cloud: false,
        }]
    );
}

#[test]
fn read_discover_cards_support_common_section_shapes() {
    let playlists = json!({
        "playlists": [{
            "id": 1,
            "name": "Playlist",
            "creator": { "nickname": "Ada" },
            "coverImgUrl": "playlist.jpg",
            "updateTime": 1710000000000_i64
        }],
        "more": true
    });
    let albums = json!({
        "albums": [{
            "id": 2,
            "name": "Album",
            "artists": [{ "name": "Artist" }],
            "picUrl": "album.jpg",
            "publishTime": 1710000000001_i64
        }],
        "total": 100
    });
    let artists = json!({
        "artists": [{
            "id": 3,
            "name": "Singer",
            "img1v1Url": "artist.jpg"
        }]
    });

    let playlist_card = &read_discover_playlist_cards(&playlists)[0];
    assert_eq!(playlist_card.subtitle.as_deref(), Some("Ada"));
    assert_eq!(playlist_card.cursor, Some(1710000000000));
    assert!(read_page_has_more(&playlists, 50, 0, 1));

    let album_card = &read_discover_album_cards(&albums)[0];
    assert_eq!(album_card.subtitle.as_deref(), Some("Artist"));
    assert_eq!(album_card.cursor, Some(1710000000001));
    assert!(read_page_has_more(&albums, 50, 0, 1));

    let artist_card = &read_discover_artist_cards(&artists)[0];
    assert_eq!(artist_card.cover_url.as_deref(), Some("artist.jpg"));
}

#[test]
fn read_discover_toplists_categories_and_wrapped_tracks() {
    let toplists = json!({
        "list": [{
            "id": 4,
            "name": "Hot",
            "updateTip": "daily",
            "description": "desc",
            "coverImgUrl": "top.jpg",
            "ToplistType": "S",
            "tracks": [
                { "first": "Song", "second": "Artist" },
                { "name": "Modern", "ar": [{ "name": "A" }, { "name": "B" }] }
            ]
        }]
    });
    let categories = json!({
        "categories": { "0": "语种" },
        "sub": [{ "name": "华语", "category": 0, "hot": true }]
    });
    let hq_tags = json!({
        "tags": [{ "name": "华语" }]
    });
    let top_songs = json!({
        "data": [{
            "song": {
                "id": 5,
                "name": "Top Song",
                "artists": [{ "name": "Singer" }],
                "album": { "name": "Album", "picUrl": "song.jpg" },
                "duration": 210000
            }
        }]
    });

    let toplist = &read_discover_toplists(&toplists)[0];
    assert!(toplist.is_official);
    assert_eq!(toplist.tracks[1].artist.as_deref(), Some("A, B"));

    let category_state = read_discover_playlist_categories(&categories, &hq_tags);
    assert_eq!(
        category_state.categories.get(&0).map(String::as_str),
        Some("语种")
    );
    assert_eq!(category_state.entries[0].name, "华语");
    assert_eq!(category_state.hq_names, vec!["华语".to_string()]);

    assert_eq!(
        read_top_song_tracks(&top_songs),
        vec![NcmTrackSummary {
            id: "ncm-song-5".to_string(),
            song_id: crate::TrackId::Ncm(5),
            source_path: "https://music.163.com/#/song?id=5".to_string(),
            title: Some("Top Song".to_string()),
            artist: Some("Singer".to_string()),
            album: Some("Album".to_string()),
            duration_secs: Some(210.0),
            artwork_url: Some("song.jpg".to_string()),
            size_bytes: None,
            quality_label: None,
            privilege_tag: None,
            explicit: false,
            original_tag: None,
            mv_id: None,
            is_cloud: false,
        }]
    );
}

#[test]
fn read_home_feed_cards_support_common_section_shapes() {
    let personalized = json!({
        "result": [{
            "id": 1,
            "name": "Playlist",
            "copywriter": "copy",
            "picUrl": "playlist.jpg",
            "playCount": 1234,
            "description": "desc"
        }]
    });
    let resource = json!({
        "recommend": [{
            "id": 2,
            "name": "Daily",
            "creator": { "nickname": "Ada" },
            "picUrl": "daily.jpg",
            "playcount": 4321
        }]
    });
    let albums = json!({
        "albums": [{
            "id": 3,
            "name": "Album",
            "artist": { "name": "Artist" },
            "picUrl": "album.jpg"
        }]
    });
    let artists = json!({
        "artists": [{
            "id": 4,
            "name": "Singer",
            "img1v1Url": "artist.jpg"
        }]
    });

    assert_eq!(
        read_personalized_playlist_cards(&personalized)[0].title,
        "Playlist"
    );
    assert_eq!(
        read_recommend_resource_cards(&resource)[0]
            .subtitle
            .as_deref(),
        Some("Ada")
    );
    assert_eq!(
        read_newest_album_cards(&albums)[0].subtitle.as_deref(),
        Some("Artist")
    );
    assert_eq!(
        read_top_artist_cards(&artists)[0].cover_url.as_deref(),
        Some("artist.jpg")
    );
}

#[test]
fn read_home_feed_radar() {
    let radar = json!({
        "playlist": {
            "id": 7,
            "name": "Radar",
            "creator": { "nickname": "NetEase" },
            "coverImgUrl": "radar.jpg",
            "playCount": 777,
            "description": "fresh"
        }
    });
    let card = read_radar_playlist_card(&radar).expect("radar card");
    assert_eq!(card.title, "Radar");
    assert_eq!(card.cover_url.as_deref(), Some("radar.jpg"));
}

#[test]
fn read_daily_personal_and_artist_tracks_use_expected_roots() {
    let song = json!({
        "id": 9,
        "name": "Rooted",
        "artists": [{ "name": "Artist" }],
        "album": { "name": "Album", "picUrl": "cover.jpg" },
        "duration": 60000
    });

    assert_eq!(
        read_daily_song_tracks(&json!({ "data": { "dailySongs": [song.clone()] } })).len(),
        1
    );
    assert_eq!(
        read_personal_fm_tracks(&json!({ "data": [song.clone()] })).len(),
        1
    );
    assert_eq!(read_artist_tracks(&json!({ "hotSongs": [song] })).len(), 1);
}

#[test]
fn read_likelist_ids_supports_wrapped_and_root_shapes() {
    assert_eq!(
        read_likelist_ids(&json!({ "data": { "ids": [1, 2, "bad", 3] } })),
        [1, 2, 3].map(crate::TrackId::Ncm)
    );
    assert_eq!(
        read_likelist_ids(&json!({ "ids": [4, 5] })),
        [4, 5].map(crate::TrackId::Ncm)
    );
}

#[test]
fn song_projections_share_valid_metadata_and_keep_display_choices() {
    use super::browse;
    use super::parsers::read_track_summary;

    let song = json!({
        "id": 42, "name": "  Title  ",
        "alia": [" "], "transNames": [" Translation "],
        "ar": null,
        "artists": [{"id": 7, "name": " Artist "}, {"id": -1, "name": " Guest "}],
        "al": {"id": 0, "name": " ", "picUrl": " "},
        "album": {"id": 8, "name": " Album ", "blurPicUrl": " https://example.test/album.jpg "},
        "picUrl": "https://example.test/song.jpg",
        "dt": -1, "duration": 40000,
        "sq": {"br": 999000}
    });
    let browse = browse::song(&song).unwrap();
    let summary = read_track_summary(&song).unwrap();
    let detail = read_song_detail(&json!({"songs": [song]}), 42).unwrap();

    assert_eq!(browse.title, "Title");
    assert_eq!(summary.title, detail.title);
    assert_eq!(summary.title.as_deref(), Some(browse.title.as_str()));
    assert_eq!(browse.artist_names(), "Artist / Guest");
    assert_eq!(summary.artist.as_deref(), Some("Artist, Guest"));
    assert_eq!(detail.artist, summary.artist);
    assert_eq!(browse.artists.len(), 2);
    assert_eq!(browse.artists[0].id.as_ref().unwrap().native_id(), "7");
    assert_eq!(browse.artists[0].name, "Artist");
    assert_eq!(browse.artists[1].id, None);
    assert_eq!(browse.artists[1].name, "Guest");
    assert_eq!(
        detail.artists,
        vec![NcmArtistSummary {
            id: 7,
            name: "Artist".into()
        }]
    );
    assert_eq!(browse.album_name(), "Album");
    assert_eq!(summary.album, detail.album);
    assert_eq!(
        browse
            .album
            .as_ref()
            .unwrap()
            .id
            .as_ref()
            .unwrap()
            .native_id(),
        "8"
    );
    assert_eq!(detail.album_id, Some(8));
    assert_eq!(
        browse.artwork_url.as_deref(),
        Some("https://example.test/album.jpg")
    );
    assert_eq!(summary.artwork_url, browse.artwork_url);
    assert_eq!(detail.cover_url, browse.artwork_url);
    assert_eq!(browse.duration_secs, Some(40.0));
    assert_eq!(summary.duration_secs, Some(40.0));
    assert!(browse.ncm.as_ref().unwrap().alias.is_empty());
    assert_eq!(detail.alias.as_deref(), Some("Translation"));
    assert_eq!(browse.quality_label, summary.quality_label);
}

#[test]
fn song_detail_preserves_partial_metadata_without_a_browsable_identity() {
    use super::browse;
    use super::parsers::read_track_summary;

    let song = json!({
        "artist": {"id": 12, "name": "Artist"},
        "album": "Album", "coverUrl": "metadata-cover.jpg"
    });
    assert!(browse::song(&song).is_none());
    assert!(read_track_summary(&song).is_none());
    let detail = read_song_detail(&json!({"songs": [song]}), 42).unwrap();
    assert_eq!(detail.title, None);
    assert_eq!(detail.artist.as_deref(), Some("Artist"));
    assert_eq!(
        detail.artists,
        vec![NcmArtistSummary {
            id: 12,
            name: "Artist".into()
        }]
    );
    assert_eq!(detail.album.as_deref(), Some("Album"));
    assert_eq!(detail.cover_url.as_deref(), Some("metadata-cover.jpg"));
}

#[test]
fn song_projections_require_quality_evidence_and_share_its_priority() {
    use super::browse;
    use super::parsers::read_track_summary;

    for (evidence, expected) in [
        (json!({"hr": {}, "sq": {}, "h": {"br": 0}}), None),
        (
            json!({"hr": {"br": -1}, "sq": {"br": 999000}}),
            Some("Lossless"),
        ),
        (
            json!({"hrMusic": {"br": 0, "bitrate": 1920000}}),
            Some("Hi-Res"),
        ),
        (json!({"level": " LOSSLESS "}), Some("Lossless")),
        (
            json!({"level": "exhigh", "privilege": {"maxBrLevel": "hires"}}),
            Some("Hi-Res"),
        ),
        (
            json!({"sq": {"br": 999000}, "privilege": {"downloadMaxBrLevel": "jymaster"}}),
            Some("Master"),
        ),
        (json!({"dbMusic": {"bitrate": 1000}}), Some("Dolby")),
        (json!({"sk": {"br": 1000}}), Some("Spatial")),
        (json!({"je": {"br": 1000}}), Some("Surround")),
        (json!({"h": {"br": 320000}}), Some("HQ")),
        (json!({"mMusic": {"br": 192000}}), Some("MQ")),
        (json!({"lMusic": {"br": 128000}}), Some("LQ")),
    ] {
        let mut song = evidence;
        song["id"] = json!(42);
        song["name"] = json!("Song");
        let browse = browse::song(&song).unwrap();
        let summary = read_track_summary(&song).unwrap();
        assert_eq!(browse.quality_label.as_deref(), expected, "{song}");
        assert_eq!(summary.quality_label.as_deref(), expected, "{song}");
    }

    let track = browse::song(&json!({
        "id": 42, "name": "Song",
        "je": {"br": 2500000}, "sq": {"br": 999000}
    }))
    .unwrap();
    assert_eq!(track.quality_label.as_deref(), Some("Surround"));
    assert_eq!(
        track.ncm.unwrap().list_quality_label.as_deref(),
        Some("Lossless")
    );
}
