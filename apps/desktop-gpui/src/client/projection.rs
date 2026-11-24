use super::*;
use crate::model::{LibraryFolder, LibraryRoot, Track, Word};
use sumi_app::application::assets::CurrentLyricsRequest;
pub(super) fn fetch_artwork(app: &AppServices, id: &str) -> Result<Option<(Vec<u8>, String)>> {
    match app.assets().cover(id.into())?.blocking_result() {
        Ok(cover) => Ok(Some((cover.bytes.to_vec(), cover.mime_type))),
        Err(AppError::NotFound(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
// The service derives song identity from the captured track, not a potentially
// newer UI snapshot. Both player surfaces consume the same projected result.
pub(super) fn fetch_lyrics(
    app: &AppServices,
    lyric_dirs: Vec<String>,
    cancel: Cancellation,
) -> Result<Lyrics> {
    let value = app
        .assets()
        .current_lyrics(
            CurrentLyricsRequest {
                song_id: None,
                lyric_dirs,
            },
            cancel,
        )?
        .blocking_result()?;
    let format = if value.lyrics.is_empty() {
        None
    } else {
        Some(
            match value
                .source
                .as_deref()
                .unwrap_or_default()
                .rsplit(':')
                .next()
                .unwrap_or_default()
            {
                "ttml" => "TTML",
                "lrc" => "LRC",
                "yrc" => "YRC",
                "qrc" => "QRC",
                "lys" => "LYS",
                "eslrc" => "ESLRC",
                "srt" => "SRT",
                "ass" => "ASS",
                "ssa" => "SSA",
                _ => "LYRIC",
            },
        )
    };
    let lines: Vec<_> = value
        .lyrics
        .into_iter()
        .map(|line| LyricLine {
            time: line.time,
            end_time: line.end_time,
            text: line.text,
            translated: line.translated,
            roman: line.roman,
            words: line
                .words
                .unwrap_or_default()
                .into_iter()
                .map(|word| Word {
                    start_time: word.start_time,
                    end_time: word.end_time,
                    text: word.text,
                })
                .collect(),
        })
        .collect();
    if !validate_lyrics(&lines) {
        return Err(AppError::InvalidInput("Invalid lyric timing".into()).into());
    }
    Ok(Lyrics {
        lines: Arc::new(crate::lyric_content::prepare(lines)),
        format,
        source: value.source,
        ..Lyrics::default()
    })
}
pub(super) fn fetch_library(app: &AppServices, known: String) -> Result<Option<Library>> {
    let Some(snapshot) = app.library().catalog_if_changed(known)?.blocking_result()? else {
        return Ok(None);
    };
    let snapshot = Arc::unwrap_or_clone(snapshot);
    Ok(Some(Library {
        revision: snapshot.stats.revision,
        total_count: snapshot.stats.total_count as usize,
        total_size_bytes: snapshot.stats.total_size_bytes,
        tracks: snapshot
            .tracks
            .into_iter()
            .map(|t| Track {
                created_at: t.created_at,
                source_path: t.source_path,
                modified_at: t.modified_at,
                track_number: t.track_number,
                disc_number: t.disc_number,
                added_at: Some(t.added_at_epoch_secs),
                updated_at: Some(t.updated_at_epoch_secs),
                track_key: t.track_key as u64,
                media_id: t.media_id,
                file_name: t.file_name,
                codec: t.codec,
                folder_key: t.folder_key,
                title: t.title,
                artist: t.artist,
                album: t.album,
                duration_secs: t.duration_secs,
                size_bytes: t.size_bytes,
                sample_rate: t.sample_rate,
                bits_per_sample: t.bits_per_sample,
                bitrate_bps: t.bitrate_bps,
            })
            .collect(),
        folders: snapshot
            .folders
            .into_iter()
            .map(|f| LibraryFolder {
                key: f.key,
                path: f.path,
            })
            .collect(),
        roots: snapshot
            .roots
            .into_iter()
            .map(|r| LibraryRoot {
                source_kind: r.source_kind,
                source_path: r.source_path,
            })
            .collect(),
    }))
}
impl From<sumi_app::app_database::QueueEntryRecord> for QueueEntry {
    fn from(e: sumi_app::app_database::QueueEntryRecord) -> Self {
        Self {
            entry_id: e.entry_id as u64,
            order_index: e.shuffle_index.unwrap_or(e.position_index),
            source_path: e.source_path,
            status: e.status,
            title: e.title,
            artist: e.artist,
            album: e.album,
            media_id: e.media_id,
            duration_secs: e.duration_secs,
            external_artwork_url: e.external_artwork_url,
        }
    }
}
