use super::*;
use crate::model::{Library, Word};
use sumi_application::application::assets::{CurrentLyricsRequest, LyricsRequestControl};
pub(super) fn fetch_artwork(app: &AppServices, id: &str) -> Result<Option<Arc<[u8]>>> {
    match app.assets().cover(id.into())?.blocking_result() {
        Ok(cover) => Ok(Some(cover.bytes)),
        Err(AppError::NotFound(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
// The service derives song identity from the captured track, not a potentially
// newer UI snapshot. Both player surfaces consume the same projected result.
pub(super) fn fetch_lyrics(
    app: &AppServices,
    lyric_dirs: Vec<String>,
    control: LyricsRequestControl,
) -> Result<Lyrics> {
    let value = app
        .assets()
        .current_lyrics(
            CurrentLyricsRequest {
                song_id: None,
                lyric_dirs,
            },
            control,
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
pub(super) fn fetch_library(app: &AppServices, known: String) -> Result<Option<Arc<Library>>> {
    let Some(snapshot) = app.library().catalog_if_changed(known)?.blocking_result()? else {
        return Ok(None);
    };
    Ok(Some(snapshot))
}
