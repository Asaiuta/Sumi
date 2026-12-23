use super::*;
use crate::local_catalog::Library;
use sumi_application::application::assets::{
    CurrentLyrics, CurrentLyricsRequest, LyricResolutionOptions, LyricsRequestControl,
};
pub(super) async fn fetch_artwork(app: &AppServices, id: &str) -> Result<Option<Arc<[u8]>>> {
    match app.assets().cover(id.into())?.result().await {
        Ok(cover) => Ok(Some(cover.bytes)),
        Err(AppError::NotFound(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
pub(super) async fn fetch_external_artwork(
    app: &AppServices,
    url: &str,
) -> Result<Option<Arc<[u8]>>> {
    let cover = app.assets().remote_cover(url.to_owned())?.result().await?;
    Ok(cover.map(|cover| cover.bytes))
}
pub(super) async fn fetch_playback_artwork(
    app: &AppServices,
    media_id: Option<&str>,
    external_url: Option<&str>,
    has_cover_art: bool,
) -> Result<Option<Arc<[u8]>>> {
    if has_cover_art && let Some(media_id) = media_id {
        let cover = fetch_artwork(app, media_id).await?;
        if cover.is_some() || external_url.is_none() {
            return Ok(cover);
        }
    }
    match external_url {
        Some(url) => fetch_external_artwork(app, url).await,
        None => Ok(None),
    }
}
// The service derives song identity from the captured track, not a potentially
// newer UI snapshot. Both player surfaces consume the same projected result.
pub(super) async fn fetch_lyrics(
    app: &AppServices,
    lyric_dirs: Vec<String>,
    options: LyricResolutionOptions,
    processing: crate::preferences::LyricProcessing,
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
    let mut projected = None;
    let completion = loop {
        let update = control.wait_update(version).await;
        if update.finished || control.is_cancelled() {
            break Ok(update.version);
        }
        if update.version > version {
            version = update.version;
            if let Some(value) = update.value {
                match project_lyrics(value, processing).await {
                    Ok(value) => {
                        publish(value.clone());
                        projected = Some(value);
                    }
                    Err(error) => {
                        control.cancel();
                        break Err(error);
                    }
                }
            }
        }
    };
    // The final publication can precede the ticket while the cache write runs.
    // Drain on every path, keeping only the control's dependency checks alive.
    let result = ticket.result().await;
    control.release_finished_value();
    let final_version = completion?;
    let value = result?;
    if control.is_cancelled() {
        return Err(AppError::Cancelled.into());
    }
    if version == final_version
        && let Some(projected) = projected
    {
        return Ok(projected);
    }
    let value = project_lyrics(value, processing).await?;
    publish(value.clone());
    Ok(value)
}

async fn project_lyrics(
    value: CurrentLyrics,
    processing: crate::preferences::LyricProcessing,
) -> Result<Lyrics> {
    tokio::task::spawn_blocking(move || prepare_lyrics(value, processing)).await?
}

fn prepare_lyrics(
    value: CurrentLyrics,
    processing: crate::preferences::LyricProcessing,
) -> Result<Lyrics> {
    let format = (!value.lyrics.is_empty()).then(|| value.format.label());
    let lines: Vec<_> = Arc::unwrap_or_clone(value.lyrics)
        .into_iter()
        .map(|line| LyricLine {
            time: line.time,
            end_time: line.end_time,
            text: line.text,
            translated: line.translated,
            roman: line.roman,
            speaker: line.speaker,
            background: line.background,
            words: line.words.unwrap_or_default(),
        })
        .collect();
    if !validate_lyrics(&lines) {
        return Err(AppError::InvalidInput("Invalid lyric timing".into()).into());
    }
    let lines = crate::lyric_content::prepare_with_options(lines, value.format, processing)
        .map_err(AppError::Failed)?;
    Ok(Lyrics {
        lines: Arc::new(lines),
        format,
        source: value.source,
        ..Lyrics::default()
    })
}
pub(super) async fn fetch_library(
    app: &AppServices,
    known: String,
) -> Result<Option<Arc<Library>>> {
    let Some(snapshot) = app.library().catalog_if_changed(known)?.result().await? else {
        return Ok(None);
    };
    Ok(Some(snapshot))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_application::application::{assets::LyricFormat, lyrics::LyricWord};

    #[test]
    fn shared_and_owned_lyrics_preserve_the_same_word_metadata() {
        let value = CurrentLyrics {
            format: LyricFormat::Krc,
            source: Some("kugou:krc".into()),
            lyrics: Arc::new(vec![sumi_application::application::lyrics::LyricLine {
                time: 1.0,
                end_time: Some(2.0),
                text: "歌".into(),
                translated: Some("song".into()),
                roman: Some("uta".into()),
                speaker: Some(1),
                background: vec![],
                words: Some(vec![LyricWord {
                    start_time: 1.0,
                    end_time: 2.0,
                    text: "歌".into(),
                    roman: Some("uta".into()),
                    ruby: Some("うた".into()),
                }]),
            }]),
        };
        let raw = Arc::downgrade(&value.lyrics);
        let shared = prepare_lyrics(value.clone(), Default::default()).unwrap();
        assert_eq!(raw.strong_count(), 1);
        assert_eq!(
            shared.lines[0].words,
            *value.lyrics[0].words.as_ref().unwrap()
        );
        let owned = prepare_lyrics(value, Default::default()).unwrap();
        assert!(raw.upgrade().is_none());
        assert_eq!(owned.lines[0].words, shared.lines[0].words);
        assert_eq!(owned.lines[0].translated.as_deref(), Some("song"));
        assert_eq!(owned.source.as_deref(), Some("kugou:krc"));
        assert_eq!(owned.format, Some("KRC"));
    }
}
