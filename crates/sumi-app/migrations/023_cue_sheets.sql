CREATE TABLE IF NOT EXISTS cue_sheets (
    cue_id TEXT PRIMARY KEY,
    source_path TEXT NOT NULL UNIQUE,
    title TEXT,
    performer TEXT,
    encoding TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS cue_sheet_memberships (
    root_id INTEGER NOT NULL,
    cue_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (root_id, cue_id),
    FOREIGN KEY (root_id) REFERENCES library_roots(root_id) ON DELETE CASCADE,
    FOREIGN KEY (cue_id) REFERENCES cue_sheets(cue_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_cue_sheet_memberships_cue_id
    ON cue_sheet_memberships(cue_id, root_id);

CREATE TABLE IF NOT EXISTS cue_tracks (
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

CREATE INDEX IF NOT EXISTS idx_cue_tracks_physical_media_id
    ON cue_tracks(physical_media_id);
