BEGIN IMMEDIATE;

CREATE TABLE analysis_tasks (
    task_id       INTEGER PRIMARY KEY,
    task_type     TEXT NOT NULL,
    source_path   TEXT NOT NULL,
    status        TEXT NOT NULL,
    store_result  INTEGER NOT NULL DEFAULT 1,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    result_json   TEXT,
    error_text    TEXT
);

CREATE TABLE catalog_revision (id INTEGER PRIMARY KEY CHECK (id = 1), revision INTEGER NOT NULL, projection_revision INTEGER NOT NULL DEFAULT 0);
INSERT INTO catalog_revision (id, revision) VALUES (1, 0);

CREATE TABLE cover_art_cache (
    cover_art_id  TEXT PRIMARY KEY,
    media_id       TEXT NOT NULL,
    mime_type      TEXT,
    image_bytes    BLOB,
    file_path      TEXT,
    byte_len       INTEGER NOT NULL,
    created_at     INTEGER NOT NULL,
    FOREIGN KEY(media_id) REFERENCES media_items(media_id) ON DELETE CASCADE
);

CREATE TABLE cue_sheet_memberships (
    root_id INTEGER NOT NULL,
    cue_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (root_id, cue_id),
    FOREIGN KEY (root_id) REFERENCES library_roots(root_id) ON DELETE CASCADE,
    FOREIGN KEY (cue_id) REFERENCES cue_sheets(cue_id) ON DELETE CASCADE
);

CREATE TABLE cue_sheets (
    cue_id TEXT PRIMARY KEY,
    source_path TEXT NOT NULL UNIQUE,
    title TEXT,
    performer TEXT,
    encoding TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE cue_tracks (
    media_id TEXT PRIMARY KEY,
    cue_id TEXT NOT NULL,
    track_number INTEGER NOT NULL,
    source_path TEXT NOT NULL UNIQUE,
    physical_media_id TEXT NOT NULL,
    start_tick INTEGER NOT NULL,
    end_tick INTEGER,
    file_index INTEGER NOT NULL,
    title TEXT,
    performer TEXT,
    FOREIGN KEY (media_id) REFERENCES media_items(media_id) ON DELETE CASCADE,
    FOREIGN KEY (cue_id) REFERENCES cue_sheets(cue_id) ON DELETE CASCADE,
    FOREIGN KEY (physical_media_id) REFERENCES media_items(media_id) ON DELETE CASCADE,
    UNIQUE (cue_id, track_number)
);

CREATE TABLE download_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id TEXT NOT NULL,
    quality TEXT NOT NULL,
    user_id INTEGER,
    status TEXT NOT NULL CHECK(status IN ('queued','downloading','paused','done','failed','cancelled')),
    generation INTEGER NOT NULL DEFAULT 0,
    payload TEXT NOT NULL
);

CREATE TABLE download_scan_roots (root_id INTEGER PRIMARY KEY);

CREATE TABLE downloaded_files (
    path TEXT PRIMARY KEY,
    track_id TEXT NOT NULL,
    quality TEXT NOT NULL,
    fingerprint TEXT NOT NULL
);

CREATE TABLE library_root_memberships (
    root_id    INTEGER NOT NULL,
    media_id   TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (root_id, media_id),
    FOREIGN KEY(root_id) REFERENCES library_roots(root_id) ON DELETE CASCADE,
    FOREIGN KEY(media_id) REFERENCES media_items(media_id) ON DELETE CASCADE
);

CREATE TABLE "library_roots" (
    root_id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_key TEXT,
    source_path TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    display_name TEXT NOT NULL,
    scan_status TEXT NOT NULL DEFAULT 'idle',
    track_count INTEGER NOT NULL DEFAULT 0,
    last_scan_started_at INTEGER,
    last_scan_finished_at INTEGER,
    updated_at INTEGER NOT NULL
, cue_encoding TEXT NOT NULL DEFAULT 'auto');

CREATE TABLE library_scan_probe_failures (
    root_id INTEGER NOT NULL,
    source_path TEXT NOT NULL,
    mtime REAL NOT NULL,
    size_bytes INTEGER NOT NULL,
    attempts INTEGER NOT NULL CHECK (attempts > 0),
    retry_after_epoch_secs INTEGER NOT NULL,
    PRIMARY KEY (root_id, source_path),
    FOREIGN KEY (root_id) REFERENCES library_roots(root_id) ON DELETE CASCADE
);

CREATE TABLE listening_sessions (
    id INTEGER PRIMARY KEY,
    playback_session_id INTEGER NOT NULL REFERENCES playback_sessions(session_id) ON DELETE CASCADE,
    media_id TEXT NOT NULL REFERENCES media_items(media_id) ON DELETE CASCADE,
    started_at INTEGER NOT NULL,
    listened_ms INTEGER NOT NULL DEFAULT 0 CHECK (listened_ms >= 0),
    finalized INTEGER NOT NULL DEFAULT 0 CHECK (finalized IN (0, 1))
);

CREATE TABLE local_playlist_items (
                playlist_id    TEXT NOT NULL,
                media_id       TEXT NOT NULL,
                position_index INTEGER NOT NULL,
                added_at       INTEGER NOT NULL,
                PRIMARY KEY(playlist_id, media_id),
                FOREIGN KEY(playlist_id) REFERENCES local_playlists(playlist_id) ON DELETE CASCADE,
                FOREIGN KEY(media_id) REFERENCES media_items(media_id) ON DELETE CASCADE
            );

CREATE TABLE local_playlists (
                playlist_id    TEXT PRIMARY KEY,
                name           TEXT NOT NULL,
                description    TEXT,
                cover_media_id TEXT,
                created_at     INTEGER NOT NULL,
                updated_at     INTEGER NOT NULL,
                FOREIGN KEY(cover_media_id) REFERENCES media_items(media_id) ON DELETE SET NULL
            );

CREATE TABLE local_track_likes (
    media_id TEXT PRIMARY KEY REFERENCES media_items(media_id) ON DELETE CASCADE,
    liked_order INTEGER NOT NULL
, added_at_epoch_secs INTEGER);

CREATE TABLE media_items (
    media_id       TEXT PRIMARY KEY,
    source_path    TEXT NOT NULL UNIQUE,
    source_kind    TEXT NOT NULL,
    title          TEXT,
    artist         TEXT,
    album          TEXT,
    track_number   INTEGER,
    disc_number    INTEGER,
    genre          TEXT,
    year           INTEGER,
    duration_secs  REAL,
    sample_rate    INTEGER,
    channels       INTEGER,
    bitrate_bps    REAL,
    bits_per_sample INTEGER,
    external_artwork_url TEXT,
    added_at       INTEGER NOT NULL,
    file_created_at REAL,
    updated_at     INTEGER NOT NULL
, mtime REAL, size_bytes INTEGER, codec TEXT);

CREATE TABLE ncm_account_state (
                state_key       TEXT PRIMARY KEY,
                active_user_id  INTEGER,
                updated_at_ms   INTEGER NOT NULL
            );

CREATE TABLE ncm_accounts (
                user_id         INTEGER PRIMARY KEY,
                nickname        TEXT,
                avatar_url      TEXT,
                cookie_ciphertext BLOB NOT NULL DEFAULT X'' CHECK (typeof(cookie_ciphertext) = 'blob'),
                vip_type        INTEGER,
                level           INTEGER,
                signin_at_ms    INTEGER,
                added_at_ms     INTEGER NOT NULL,
                refreshed_at_ms INTEGER NOT NULL
            );

CREATE TABLE ncm_daily_archive (
    user_id INTEGER NOT NULL REFERENCES ncm_accounts(user_id) ON DELETE CASCADE,
    day TEXT NOT NULL,
    tracks_json TEXT NOT NULL CHECK (length(tracks_json) <= 262144),
    PRIMARY KEY (user_id, day)
);

CREATE TABLE online_track_sources (
    media_id        TEXT PRIMARY KEY,
    source_path     TEXT NOT NULL,
    provider        TEXT NOT NULL,
    track_id        TEXT NOT NULL,
    source_page_url TEXT,
    resolved_at     INTEGER NOT NULL,
    scrobbled_at    INTEGER,
    scrobble_secs   INTEGER,
    FOREIGN KEY(media_id) REFERENCES media_items(media_id) ON DELETE CASCADE
);

CREATE TABLE playback_history (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id     INTEGER,
    media_id       TEXT,
    source_path    TEXT NOT NULL,
    event_type     TEXT NOT NULL,
    event_at       INTEGER NOT NULL,
    position_secs  REAL,
    payload_json   TEXT,
    FOREIGN KEY(session_id) REFERENCES playback_sessions(session_id)
);

CREATE TABLE playback_queue_entries (
    entry_id         INTEGER PRIMARY KEY AUTOINCREMENT,
    queue_id         TEXT NOT NULL,
    position_index   INTEGER NOT NULL,
    shuffle_index    INTEGER,
    source_path      TEXT CHECK (source_path IS NULL OR length(source_path) > 0),
    source_key       TEXT REFERENCES webdav_sources(source_key) ON DELETE SET NULL,
    source_identity  TEXT NOT NULL DEFAULT 'public'
                     CHECK (source_identity IN ('public', 'webdav', 'media_server')),
    media_id         TEXT,
    track_id         TEXT,
    media_server_id  TEXT,
    media_server_item_id TEXT,
    media_server_revision INTEGER,
    status           TEXT NOT NULL DEFAULT 'queued',
    added_at         INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
, online_user_id INTEGER, online_title TEXT, online_artist TEXT, online_album TEXT, online_duration REAL, online_artwork TEXT, online_provider_metadata TEXT,
    CHECK (source_path IS NOT NULL OR (
        (track_id IS NOT NULL AND source_identity = 'public' AND source_key IS NULL)
        OR (source_identity = 'media_server' AND track_id IS NULL)
    )),
    CHECK (source_identity = 'webdav' OR source_key IS NULL),
    CHECK (
        (source_identity = 'media_server'
            AND source_path IS NULL
            AND track_id IS NULL
            AND media_server_id IS NOT NULL
            AND length(media_server_id) > 0
            AND media_server_item_id IS NOT NULL
            AND length(media_server_item_id) > 0
            AND media_server_revision > 0)
        OR
        (source_identity <> 'media_server'
            AND media_server_id IS NULL
            AND media_server_item_id IS NULL
            AND media_server_revision IS NULL)
    ));

CREATE TABLE playback_queue_state (
    queue_key            TEXT PRIMARY KEY,
    current_entry_id     INTEGER,
    current_track_path   TEXT,
    pending_track_path   TEXT,
    shuffle_enabled      INTEGER NOT NULL DEFAULT 0,
    needs_preload        INTEGER NOT NULL DEFAULT 0,
    pending_ready        INTEGER NOT NULL DEFAULT 0,
    updated_at           INTEGER NOT NULL
, heartbeat_user_id INTEGER);

CREATE TABLE playback_sessions (
    session_id       INTEGER PRIMARY KEY AUTOINCREMENT,
    media_id         TEXT,
    source_path      TEXT NOT NULL,
    status           TEXT NOT NULL,
    started_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    ended_at         INTEGER,
    position_secs    REAL,
    duration_secs    REAL,
    volume           REAL,
    device_id        INTEGER,
    exclusive_mode   INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(media_id) REFERENCES media_items(media_id)
);

CREATE TABLE webdav_sources (
    source_key   TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    base_url     TEXT NOT NULL,
    username     TEXT,
    password_ciphertext BLOB CHECK (password_ciphertext IS NULL OR typeof(password_ciphertext) = 'blob'),
    is_default   INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);

CREATE TABLE media_servers (
    server_id          TEXT PRIMARY KEY,
    protocol           TEXT NOT NULL CHECK (protocol IN ('subsonic', 'navidrome', 'jellyfin', 'emby')),
    origin             TEXT NOT NULL,
    base_path          TEXT NOT NULL DEFAULT '',
    display_name       TEXT NOT NULL,
    username           TEXT,
    secret_ciphertext  BLOB NOT NULL DEFAULT X'' CHECK (typeof(secret_ciphertext) = 'blob'),
    is_default         INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    revision           INTEGER NOT NULL DEFAULT 1 CHECK (revision > 0),
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    UNIQUE (protocol, origin, base_path)
);

CREATE TABLE provider_account_state (
    provider           TEXT PRIMARY KEY CHECK (provider IN ('qq', 'kugou')),
    active_account_id  TEXT,
    revision           INTEGER NOT NULL DEFAULT 1 CHECK (revision > 0),
    updated_at_ms      INTEGER NOT NULL
);

CREATE TABLE provider_accounts (
    provider           TEXT NOT NULL CHECK (provider IN ('qq', 'kugou')),
    account_id         TEXT NOT NULL CHECK (length(trim(account_id)) > 0 AND length(account_id) <= 256),
    edition            TEXT NOT NULL DEFAULT 'default',
    nickname           TEXT,
    avatar_url         TEXT,
    vip_type           INTEGER,
    secret_ciphertext  BLOB NOT NULL DEFAULT X'' CHECK (typeof(secret_ciphertext) = 'blob'),
    expires_at_ms      INTEGER,
    added_at_ms        INTEGER NOT NULL,
    refreshed_at_ms    INTEGER NOT NULL,
    PRIMARY KEY (provider, account_id)
);

CREATE INDEX idx_analysis_tasks_updated_at
    ON analysis_tasks(updated_at);

CREATE INDEX idx_cover_art_cache_media_created
    ON cover_art_cache(media_id, created_at DESC, cover_art_id DESC);

CREATE INDEX idx_cue_sheet_memberships_cue_id
    ON cue_sheet_memberships(cue_id, root_id);

CREATE INDEX idx_cue_tracks_physical_media_id
    ON cue_tracks(physical_media_id);

CREATE UNIQUE INDEX idx_download_active_track_quality
ON download_jobs(track_id, quality)
WHERE status IN ('queued','downloading','paused');

CREATE INDEX idx_download_status ON download_jobs(status, id);

CREATE INDEX idx_downloaded_track ON downloaded_files(track_id, quality);

CREATE INDEX idx_library_root_memberships_media_id
    ON library_root_memberships(media_id);

CREATE UNIQUE INDEX idx_library_roots_identity
    ON library_roots(source_kind, COALESCE(source_key, ''), source_path);

CREATE INDEX idx_library_roots_updated_at ON library_roots(updated_at DESC);

CREATE INDEX idx_listening_sessions_media ON listening_sessions(media_id);

CREATE INDEX idx_listening_sessions_started ON listening_sessions(started_at);

CREATE INDEX idx_local_playlist_items_order
                ON local_playlist_items(playlist_id, position_index ASC, media_id ASC);

CREATE INDEX idx_local_playlists_updated_at
                ON local_playlists(updated_at DESC);

CREATE INDEX idx_local_track_likes_added_at_epoch_secs
    ON local_track_likes(added_at_epoch_secs);

CREATE INDEX idx_media_items_source_path
    ON media_items(source_path);

CREATE INDEX idx_media_items_library_order
    ON media_items(lower(COALESCE(NULLIF(title, ''), source_path)), media_id);

CREATE INDEX idx_online_track_sources_track
    ON online_track_sources(provider, track_id);

CREATE INDEX idx_playback_history_event_at
    ON playback_history(event_at DESC);

CREATE INDEX idx_playback_queue_entries_queue_media
    ON playback_queue_entries(queue_id, media_id);

CREATE INDEX idx_playback_queue_entries_queue_position
    ON playback_queue_entries(queue_id, position_index ASC);

CREATE INDEX idx_playback_queue_entries_queue_shuffle
    ON playback_queue_entries(queue_id, shuffle_index ASC, entry_id ASC);

CREATE INDEX idx_playback_queue_entries_queue_track
    ON playback_queue_entries(queue_id, track_id);

CREATE INDEX idx_playback_queue_entries_source_key
    ON playback_queue_entries(source_key);

CREATE INDEX idx_playback_sessions_open_updated
    ON playback_sessions(ended_at, updated_at DESC, session_id DESC);

CREATE INDEX idx_playback_sessions_updated_at
    ON playback_sessions(updated_at DESC);

CREATE INDEX idx_queue_online_owner ON playback_queue_entries(online_user_id)
    WHERE online_user_id IS NOT NULL;

CREATE INDEX idx_webdav_sources_default_updated
    ON webdav_sources(is_default, updated_at DESC);

CREATE INDEX idx_media_servers_default_updated
    ON media_servers(is_default, updated_at DESC);

CREATE UNIQUE INDEX idx_media_servers_single_default
    ON media_servers(is_default)
    WHERE is_default = 1;

CREATE INDEX local_track_likes_order ON local_track_likes(liked_order DESC, media_id);

CREATE TRIGGER catalog_cover_art_cache_delete AFTER DELETE ON cover_art_cache
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_cover_art_cache_insert AFTER INSERT ON cover_art_cache
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_cover_art_cache_update AFTER UPDATE ON cover_art_cache
WHEN OLD.cover_art_id IS NOT NEW.cover_art_id
 OR OLD.media_id IS NOT NEW.media_id
 OR OLD.mime_type IS NOT NEW.mime_type
 OR OLD.image_bytes IS NOT NEW.image_bytes
 OR OLD.file_path IS NOT NEW.file_path
 OR OLD.byte_len IS NOT NEW.byte_len
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_library_root_memberships_delete AFTER DELETE ON library_root_memberships
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_library_root_memberships_insert AFTER INSERT ON library_root_memberships
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_library_root_memberships_update AFTER UPDATE ON library_root_memberships
WHEN OLD.root_id IS NOT NEW.root_id
 OR OLD.media_id IS NOT NEW.media_id
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_library_roots_delete AFTER DELETE ON library_roots
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_library_roots_insert AFTER INSERT ON library_roots
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_library_roots_update AFTER UPDATE ON library_roots
WHEN OLD.root_id IS NOT NEW.root_id
 OR OLD.source_key IS NOT NEW.source_key
 OR OLD.source_path IS NOT NEW.source_path
 OR OLD.source_kind IS NOT NEW.source_kind
 OR OLD.display_name IS NOT NEW.display_name
 OR OLD.scan_status IS NOT NEW.scan_status
 OR OLD.track_count IS NOT NEW.track_count
 OR OLD.last_scan_started_at IS NOT NEW.last_scan_started_at
 OR OLD.last_scan_finished_at IS NOT NEW.last_scan_finished_at
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_cue_tracks_delete AFTER DELETE ON cue_tracks
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_cue_tracks_insert AFTER INSERT ON cue_tracks
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_cue_tracks_update AFTER UPDATE ON cue_tracks
WHEN OLD.media_id IS NOT NEW.media_id
 OR OLD.cue_id IS NOT NEW.cue_id
 OR OLD.track_number IS NOT NEW.track_number
 OR OLD.source_path IS NOT NEW.source_path
 OR OLD.physical_media_id IS NOT NEW.physical_media_id
 OR OLD.start_tick IS NOT NEW.start_tick
 OR OLD.end_tick IS NOT NEW.end_tick
 OR OLD.file_index IS NOT NEW.file_index
 OR OLD.title IS NOT NEW.title
 OR OLD.performer IS NOT NEW.performer
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_media_items_delete AFTER DELETE ON media_items
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_media_items_insert AFTER INSERT ON media_items
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_media_items_update AFTER UPDATE ON media_items
WHEN OLD.media_id IS NOT NEW.media_id
 OR OLD.source_path IS NOT NEW.source_path
 OR OLD.source_kind IS NOT NEW.source_kind
 OR OLD.title IS NOT NEW.title
 OR OLD.artist IS NOT NEW.artist
 OR OLD.album IS NOT NEW.album
 OR OLD.track_number IS NOT NEW.track_number
 OR OLD.disc_number IS NOT NEW.disc_number
 OR OLD.genre IS NOT NEW.genre
 OR OLD.year IS NOT NEW.year
 OR OLD.duration_secs IS NOT NEW.duration_secs
 OR OLD.sample_rate IS NOT NEW.sample_rate
 OR OLD.channels IS NOT NEW.channels
 OR OLD.bitrate_bps IS NOT NEW.bitrate_bps
 OR OLD.bits_per_sample IS NOT NEW.bits_per_sample
 OR OLD.external_artwork_url IS NOT NEW.external_artwork_url
 OR OLD.size_bytes IS NOT NEW.size_bytes
 OR OLD.codec IS NOT NEW.codec
 OR OLD.added_at IS NOT NEW.added_at
 OR OLD.mtime IS NOT NEW.mtime
 OR OLD.file_created_at IS NOT NEW.file_created_at
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE INDEX idx_cleanup_analysis_tasks_source_path
    ON analysis_tasks(source_path COLLATE MEDIA_PATH);

CREATE INDEX idx_cleanup_playback_sessions_media_id
    ON playback_sessions(media_id COLLATE MEDIA_PATH);
CREATE INDEX idx_cleanup_playback_sessions_source_path
    ON playback_sessions(source_path COLLATE MEDIA_PATH);

CREATE INDEX idx_cleanup_playback_history_media_id
    ON playback_history(media_id COLLATE MEDIA_PATH);
CREATE INDEX idx_cleanup_playback_history_source_path
    ON playback_history(source_path COLLATE MEDIA_PATH);
CREATE INDEX idx_cleanup_playback_history_session_id
    ON playback_history(session_id);

CREATE INDEX idx_cleanup_playback_queue_entries_media_id
    ON playback_queue_entries(media_id COLLATE MEDIA_PATH);
CREATE INDEX idx_cleanup_playback_queue_entries_source_path
    ON playback_queue_entries(source_path COLLATE MEDIA_PATH);

CREATE INDEX idx_cleanup_playback_queue_state_current_path
    ON playback_queue_state(current_track_path COLLATE MEDIA_PATH);
CREATE INDEX idx_cleanup_playback_queue_state_pending_path
    ON playback_queue_state(pending_track_path COLLATE MEDIA_PATH);

CREATE INDEX idx_cleanup_local_playlist_items_media_id
    ON local_playlist_items(media_id COLLATE MEDIA_PATH);
CREATE INDEX idx_cleanup_local_playlists_cover_media_id
    ON local_playlists(cover_media_id COLLATE MEDIA_PATH);

CREATE INDEX idx_cleanup_online_track_sources_media_id
    ON online_track_sources(media_id COLLATE MEDIA_PATH);
CREATE INDEX idx_cleanup_online_track_sources_source_path
    ON online_track_sources(source_path COLLATE MEDIA_PATH);

CREATE INDEX idx_cleanup_cover_art_cache_media_id
    ON cover_art_cache(media_id COLLATE MEDIA_PATH);
CREATE INDEX idx_cleanup_library_root_memberships_media_id
    ON library_root_memberships(media_id COLLATE MEDIA_PATH);


CREATE TRIGGER catalog_projection_media_timestamp AFTER UPDATE OF updated_at ON media_items
WHEN OLD.updated_at IS NOT NEW.updated_at
BEGIN
    UPDATE catalog_revision SET projection_revision = projection_revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_projection_root_fields AFTER UPDATE OF updated_at, cue_encoding ON library_roots
WHEN OLD.updated_at IS NOT NEW.updated_at OR OLD.cue_encoding IS NOT NEW.cue_encoding
BEGIN
    UPDATE catalog_revision SET projection_revision = projection_revision + 1 WHERE id = 1;
END;

PRAGMA user_version = 10;
COMMIT;
