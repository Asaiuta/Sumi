-- Online identities can be queued before a stream URL is requested.
ALTER TABLE playback_queue_entries ADD COLUMN online_user_id INTEGER;
ALTER TABLE playback_queue_entries ADD COLUMN online_title TEXT;
ALTER TABLE playback_queue_entries ADD COLUMN online_artist TEXT;
ALTER TABLE playback_queue_entries ADD COLUMN online_album TEXT;
ALTER TABLE playback_queue_entries ADD COLUMN online_duration REAL;
ALTER TABLE playback_queue_entries ADD COLUMN online_artwork TEXT;
ALTER TABLE playback_queue_state ADD COLUMN heartbeat_user_id INTEGER;
CREATE INDEX idx_queue_online_owner ON playback_queue_entries(online_user_id)
    WHERE online_user_id IS NOT NULL;
