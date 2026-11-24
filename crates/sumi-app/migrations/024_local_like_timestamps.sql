ALTER TABLE local_track_likes ADD COLUMN added_at_epoch_secs INTEGER;
CREATE INDEX idx_local_track_likes_added_at_epoch_secs
    ON local_track_likes(added_at_epoch_secs);
