//! Prepare a complete, validated candidate patch before the editor changes any draft.
use super::candidate::Candidate;
use std::sync::Arc;
use sumi_application::{
    application::{
        jobs::Cancellation, lyrics::OnlineLyricFormat, ncm::types::ResolveNcmTrackLyricsRequest,
    },
    metadata::editor::{CoverChange, Field, Patch},
};

pub(super) async fn prepare(
    app: &sumi_application::application::AppServices,
    candidate: Candidate,
    expected_account: u64,
    cancel: Cancellation,
) -> anyhow::Result<Patch> {
    let request_cancel = cancel.clone();
    prepare_with(
        app,
        candidate,
        expected_account,
        cancel,
        |song_id, cover| async move {
            let lyrics = app
                .ncm()
                .track_lyrics_with_cancellation(
                    ResolveNcmTrackLyricsRequest {
                        song_id,
                        format_order: OnlineLyricFormat::default_order(),
                    },
                    request_cancel.clone(),
                )?
                .result()
                .await?;
            request_cancel.check()?;
            let artwork = if let Some(url) = cover {
                let artwork = app
                    .assets()
                    .remote_cover(url)?
                    .result()
                    .await?
                    .ok_or_else(|| {
                        anyhow::anyhow!(crate::tm!(
                            "metadata_editor.candidate_artwork_is_unavailable"
                        ))
                    })?;
                Some(artwork.bytes.to_vec())
            } else {
                None
            };
            Ok((lyrics, artwork))
        },
    )
    .await
}

// The provider boundary supplies assets; account/cancellation checks and draft
// construction are identical for real requests and deterministic offline tests.
async fn prepare_with<F, Fut>(
    app: &sumi_application::application::AppServices,
    candidate: Candidate,
    expected_account: u64,
    cancel: Cancellation,
    fetch: F,
) -> anyhow::Result<Patch>
where
    F: FnOnce(sumi_application::TrackId, Option<String>) -> Fut,
    Fut: std::future::Future<
            Output = anyhow::Result<(
                sumi_application::application::ncm::types::ResolvedNcmTrackLyrics,
                Option<Vec<u8>>,
            )>,
        >,
{
    cancel.check()?;
    let account = app.accounts().snapshot()?.result().await?.revision;
    anyhow::ensure!(
        account == expected_account,
        crate::tm!("metadata_editor.the_account_changed_match_again")
    );
    let (lyrics, artwork) = fetch(candidate.id, candidate.cover).await?;
    cancel.check()?;
    let artwork = artwork
        .map(|bytes| {
            sumi_application::metadata::editor::validate_cover(&bytes)
                .map_err(anyhow::Error::msg)?;
            Ok::<_, anyhow::Error>(Arc::<[u8]>::from(bytes))
        })
        .transpose()?;
    if app.accounts().snapshot()?.result().await?.revision != account {
        anyhow::bail!(crate::tm!(
            "metadata_editor.the_account_changed_match_again"
        ));
    }
    cancel.check()?;
    let mut patch = Patch::default();
    patch.fields[Field::Title.index()] = Some(candidate.name);
    patch.fields[Field::Artist.index()] = Some(candidate.artist);
    patch.fields[Field::Album.index()] = Some(candidate.album);
    if !lyrics.lyrics.is_empty() {
        let mut text = String::new();
        use std::fmt::Write;
        for line in lyrics.lyrics {
            let time = (line.time.max(0.) * 100.).round() as u64;
            writeln!(
                &mut text,
                "[{:02}:{:02}.{:02}]{}",
                time / 6000,
                time / 100 % 60,
                time % 100,
                line.text
            )?;
            anyhow::ensure!(
                text.len() <= Field::Lyrics.text_limit(),
                crate::tm!("metadata_editor.lyrics_exceed_256_kib")
            );
        }
        patch.fields[Field::Lyrics.index()] = Some(text);
    }
    if let Some(bytes) = artwork {
        patch.cover = CoverChange::Replace(bytes);
    }
    patch.validate().map_err(anyhow::Error::msg)?;
    Ok(patch)
}

#[cfg(test)]
mod tests;
