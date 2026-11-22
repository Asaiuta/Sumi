CREATE TABLE ncm_daily_archive (
    user_id INTEGER NOT NULL REFERENCES ncm_accounts(user_id) ON DELETE CASCADE,
    day TEXT NOT NULL,
    tracks_json TEXT NOT NULL CHECK (length(tracks_json) <= 262144),
    PRIMARY KEY (user_id, day)
);
