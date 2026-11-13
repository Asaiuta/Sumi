CREATE TABLE local_track_likes (
    media_id TEXT PRIMARY KEY REFERENCES media_items(media_id) ON DELETE CASCADE,
    liked_order INTEGER NOT NULL
);
CREATE INDEX local_track_likes_order ON local_track_likes(liked_order DESC, media_id);
