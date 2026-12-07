use super::*;
use crate::{local_catalog::Library, lyric_content::Word};
use sumi_application::application::assets::{
    CurrentLyricsRequest, LyricResolutionOptions, LyricsRequestControl,
};
pub(super) fn fetch_artwork(app: &AppServices, id: &str) -> Result<Option<Arc<[u8]>>> {
    match app.assets().cover(id.into())?.blocking_result() {
        Ok(cover) => Ok(Some(cover.bytes)),
        Err(AppError::NotFound(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
pub(super) fn fetch_external_artwork(app: &AppServices, url: &str) -> Result<Option<Arc<[u8]>>> {
    let cover = app
        .assets()
        .remote_cover(url.to_owned())?
        .blocking_result()?;
    Ok(cover.map(|cover| cover.bytes))
}
pub(super) fn fetch_playback_artwork(
    app: &AppServices,
    media_id: Option<&str>,
    external_url: Option<&str>,
    has_cover_art: bool,
) -> Result<Option<Arc<[u8]>>> {
    if has_cover_art && let Some(media_id) = media_id {
        let cover = fetch_artwork(app, media_id)?;
        if cover.is_some() || external_url.is_none() {
            return Ok(cover);
        }
    }
    match external_url {
        Some(url) => fetch_external_artwork(app, url),
        None => Ok(None),
    }
}
// The service derives song identity from the captured track, not a potentially
// newer UI snapshot. Both player surfaces consume the same projected result.
pub(super) fn fetch_lyrics(
    app: &AppServices,
    lyric_dirs: Vec<String>,
    options: LyricResolutionOptions,
    control: LyricsRequestControl,
    mut publish: impl FnMut(Lyrics),
) -> Result<Lyrics> {
    let ticket = app.assets().current_lyrics(
        CurrentLyricsRequest {
            song_id: None,
            lyric_dirs,
            options,
        },
        control.clone(),
    )?;
    let mut version = 0;
    loop {
        let update = control.wait_update(version);
        if update.version > version {
            version = update.version;
            if let Some(value) = update.value {
                match project_lyrics(value) {
                    Ok(value) => publish(value),
                    Err(error) => {
                        control.cancel();
                        let _ = ticket.blocking_result();
                        return Err(error);
                    }
                }
            }
        }
        if update.finished || control.is_cancelled() {
            break;
        }
    }
    project_lyrics(ticket.blocking_result()?)
}

fn project_lyrics(value: sumi_application::application::assets::CurrentLyrics) -> Result<Lyrics> {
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
