CREATE INDEX IF NOT EXISTS idx_cover_art_cache_media_created
    ON cover_art_cache(media_id, created_at DESC, cover_art_id DESC);

CREATE INDEX IF NOT EXISTS idx_playback_queue_entries_queue_shuffle
    ON playback_queue_entries(queue_id, shuffle_index ASC, entry_id ASC);

CREATE INDEX IF NOT EXISTS idx_playback_queue_entries_queue_media
    ON playback_queue_entries(queue_id, media_id);

CREATE INDEX IF NOT EXISTS idx_playback_queue_entries_queue_track
    ON playback_queue_entries(queue_id, track_id);

CREATE INDEX IF NOT EXISTS idx_playback_sessions_open_updated
    ON playback_sessions(ended_at, updated_at DESC, session_id DESC);

CREATE INDEX IF NOT EXISTS idx_webdav_sources_default_updated
    ON webdav_sources(is_default, updated_at DESC);
