-- Persistent content revision; playback timestamps do not invalidate the catalog.
CREATE TABLE IF NOT EXISTS catalog_revision (id INTEGER PRIMARY KEY CHECK (id = 1), revision INTEGER NOT NULL);
INSERT OR IGNORE INTO catalog_revision VALUES (1, 1);

CREATE TRIGGER IF NOT EXISTS catalog_media_items_insert AFTER INSERT ON media_items
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_media_items_delete AFTER DELETE ON media_items
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_media_items_update AFTER UPDATE ON media_items
WHEN OLD.media_id IS NOT NEW.media_id
 OR OLD.source_path IS NOT NEW.source_path
 OR OLD.source_kind IS NOT NEW.source_kind
 OR OLD.title IS NOT NEW.title
 OR OLD.artist IS NOT NEW.artist
 OR OLD.album IS NOT NEW.album
 OR OLD.track_number IS NOT NEW.track_number
 OR OLD.disc_number IS NOT NEW.disc_number
 OR OLD.genre IS NOT NEW.genre
 OR OLD.year IS NOT NEW.year
 OR OLD.duration_secs IS NOT NEW.duration_secs
 OR OLD.sample_rate IS NOT NEW.sample_rate
 OR OLD.channels IS NOT NEW.channels
 OR OLD.bitrate_bps IS NOT NEW.bitrate_bps
 OR OLD.bits_per_sample IS NOT NEW.bits_per_sample
 OR OLD.external_artwork_url IS NOT NEW.external_artwork_url
 OR OLD.size_bytes IS NOT NEW.size_bytes
 OR OLD.codec IS NOT NEW.codec
 OR OLD.added_at IS NOT NEW.added_at
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_library_root_memberships_insert AFTER INSERT ON library_root_memberships
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_library_root_memberships_delete AFTER DELETE ON library_root_memberships
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_library_root_memberships_update AFTER UPDATE ON library_root_memberships
WHEN OLD.root_id IS NOT NEW.root_id
 OR OLD.media_id IS NOT NEW.media_id
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_library_roots_insert AFTER INSERT ON library_roots
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_library_roots_delete AFTER DELETE ON library_roots
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_library_roots_update AFTER UPDATE ON library_roots
WHEN OLD.root_id IS NOT NEW.root_id
 OR OLD.source_key IS NOT NEW.source_key
 OR OLD.source_path IS NOT NEW.source_path
 OR OLD.source_kind IS NOT NEW.source_kind
 OR OLD.display_name IS NOT NEW.display_name
 OR OLD.scan_status IS NOT NEW.scan_status
 OR OLD.track_count IS NOT NEW.track_count
 OR OLD.last_scan_started_at IS NOT NEW.last_scan_started_at
 OR OLD.last_scan_finished_at IS NOT NEW.last_scan_finished_at
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_cover_art_cache_insert AFTER INSERT ON cover_art_cache
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_cover_art_cache_delete AFTER DELETE ON cover_art_cache
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER IF NOT EXISTS catalog_cover_art_cache_update AFTER UPDATE ON cover_art_cache
WHEN OLD.cover_art_id IS NOT NEW.cover_art_id
 OR OLD.media_id IS NOT NEW.media_id
 OR OLD.mime_type IS NOT NEW.mime_type
 OR OLD.image_bytes IS NOT NEW.image_bytes
 OR OLD.file_path IS NOT NEW.file_path
 OR OLD.byte_len IS NOT NEW.byte_len
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;
