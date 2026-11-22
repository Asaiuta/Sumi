CREATE TABLE IF NOT EXISTS download_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id TEXT NOT NULL,
    quality TEXT NOT NULL,
    user_id INTEGER,
    status TEXT NOT NULL CHECK(status IN ('queued','downloading','paused','done','failed','cancelled')),
    generation INTEGER NOT NULL DEFAULT 0,
    payload TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_download_active_track_quality
ON download_jobs(track_id, quality)
WHERE status IN ('queued','downloading','paused');
CREATE INDEX IF NOT EXISTS idx_download_status ON download_jobs(status, id);
CREATE TABLE IF NOT EXISTS downloaded_files (
    path TEXT PRIMARY KEY,
    track_id TEXT NOT NULL,
    quality TEXT NOT NULL,
    fingerprint TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_downloaded_track ON downloaded_files(track_id, quality);
CREATE TABLE IF NOT EXISTS download_scan_roots (root_id INTEGER PRIMARY KEY);
