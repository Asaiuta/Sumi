-- Listening duration is measured by a monotonic clock, never by seek position.
-- Separate rows represent repeat-one cycles within a playback session.
CREATE TABLE IF NOT EXISTS listening_sessions (
    id INTEGER PRIMARY KEY,
    playback_session_id INTEGER NOT NULL REFERENCES playback_sessions(session_id) ON DELETE CASCADE,
    media_id TEXT NOT NULL REFERENCES media_items(media_id) ON DELETE CASCADE,
    started_at INTEGER NOT NULL,
    listened_ms INTEGER NOT NULL DEFAULT 0 CHECK (listened_ms >= 0),
    finalized INTEGER NOT NULL DEFAULT 0 CHECK (finalized IN (0, 1))
);
CREATE INDEX IF NOT EXISTS idx_listening_sessions_started ON listening_sessions(started_at);
CREATE INDEX IF NOT EXISTS idx_listening_sessions_media ON listening_sessions(media_id);
