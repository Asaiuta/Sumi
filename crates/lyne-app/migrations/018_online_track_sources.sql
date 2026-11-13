-- Provider-neutral replacement for ncm_track_sources. Rows keep their media_id,
-- so queue, history, listening and like rows keyed by it are untouched.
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

INSERT INTO online_track_sources
    (media_id, source_path, provider, track_id, source_page_url,
     resolved_at, scrobbled_at, scrobble_secs)
SELECT media_id, source_path, 'ncm', CAST(song_id AS TEXT), source_page_url,
       resolved_at, scrobbled_at, scrobble_secs
FROM ncm_track_sources;

DROP TABLE ncm_track_sources;

CREATE INDEX idx_online_track_sources_track
    ON online_track_sources(provider, track_id);
