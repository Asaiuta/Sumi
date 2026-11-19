-- Save dependent rows before rebuilding the path-only root key. The caller owns
-- a single transaction with foreign keys enabled, including trigger restoration.
CREATE TEMP TABLE saved_root_memberships AS SELECT * FROM library_root_memberships;
CREATE TEMP TABLE saved_root_sequence AS SELECT seq FROM sqlite_sequence WHERE name = 'library_roots';
DROP TABLE library_root_memberships;
CREATE TABLE library_roots_next (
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
);
INSERT INTO library_roots_next
    (root_id, source_key, source_path, source_kind, display_name, scan_status,
     track_count, last_scan_started_at, last_scan_finished_at, updated_at)
SELECT root_id, source_key, source_path, source_kind, display_name, scan_status,
       track_count, last_scan_started_at, last_scan_finished_at, updated_at FROM library_roots;
DROP TABLE library_roots;
ALTER TABLE library_roots_next RENAME TO library_roots;
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE((SELECT seq FROM saved_root_sequence), 0)) WHERE name = 'library_roots';
DROP TABLE saved_root_sequence;
CREATE UNIQUE INDEX idx_library_roots_identity
    ON library_roots(source_kind, COALESCE(source_key, ''), source_path);
CREATE INDEX idx_library_roots_updated_at ON library_roots(updated_at DESC);
