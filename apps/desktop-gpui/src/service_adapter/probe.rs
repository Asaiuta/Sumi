//! Measurement worker wiring; the service client stores no test transport state.
use super::{Artwork, Client, Lyrics, state::Playback};
use crate::lyric_content::{LyricLine, Word};
use std::{sync::Arc, time::Instant};

pub(crate) fn publish_track_id(client: &Client, track_id: Option<sumi_application::TrackId>) {
    if client.state.update_playback(|playback| {
        if playback.track_id == track_id {
            return false;
        }
        playback.track_id = track_id;
        true
    }) {
        client.updates.publish(crate::updates::TRACK);
    }
}

pub(crate) fn dynamic_island_lyrics(client: &Client, enabled: bool) {
    const PATH: &str = "sumi-native-probe://dynamic-island";
    if !enabled {
        let cleared = client.state.update_playback(|playback| {
            if playback.file_path.as_deref() != Some(PATH) {
                return false;
            }
            *playback = Playback::default();
            true
        });
        if cleared {
            client.state.update_track_if(
                |playback| playback.file_path.is_none(),
                |lyrics, artwork| {
                    *lyrics = Lyrics::default();
                    *artwork = Artwork::default();
                },
            );
            client.updates.publish(
                crate::updates::PLAYBACK | crate::updates::LYRICS | crate::updates::ARTWORK,
            );
        }
        return;
    }

    let now = Instant::now();
    client.state.update_playback(|playback| {
        *playback = Playback {
            playing: true,
            paused: false,
            duration: 12.,
            position: 0.2,
            anchor: now,
            title: "夜风从窗边掠过".into(),
            artist: "Visual Fixture".into(),
            file_path: Some(PATH.into()),
            ..Playback::default()
        };
        true
    });
    // Keep this second row much wider than the first so native Smooth-width
    // probes have a measurable resize; this fixture is not parity evidence.
    let lines = vec![
        line(
            0.,
            4.,
            "月光照进窗边",
            "Moonlight through the window",
            &[(0., 1.1, "月光"), (1.1, 2.3, "照进"), (2.3, 4., "窗边")],
        ),
        line(
            4.,
            8.,
            "晚风轻轻吹过旧城屋檐下的灯火",
            "The night breeze drifts by",
            &[
                (4., 5.2, "晚风"),
                (5.2, 6.4, "轻轻"),
                (6.4, 8., "吹过旧城屋檐下的灯火"),
            ],
        ),
        line(
            8.,
            12.,
            "星河落在屋檐",
            "Stars settle on the eaves",
            &[(8., 9.2, "星河"), (9.2, 10.5, "落在"), (10.5, 12., "屋檐")],
        ),
    ];
    let _ = client.state.update_track_if(
        |playback| playback.file_path.as_deref() == Some(PATH),
        |lyrics, artwork| {
            *lyrics = Lyrics {
                source: Some("native-probe".into()),
                track: Some(PATH.into()),
                lines: Arc::new(lines),
                revision: lyrics.revision.wrapping_add(1),
                ..Lyrics::default()
            };
            *artwork = Artwork::default();
        },
    );
    client
        .updates
        .publish(crate::updates::PLAYBACK | crate::updates::LYRICS | crate::updates::ARTWORK);
}

fn line(
    time: f64,
    end_time: f64,
    text: &str,
    translated: &str,
    words: &[(f64, f64, &str)],
) -> LyricLine {
    LyricLine {
        time,
        end_time: Some(end_time),
        text: text.into(),
        translated: Some(translated.into()),
        roman: None,
        words: words
            .iter()
            .map(|(start_time, end_time, text)| Word {
                start_time: *start_time,
                end_time: *end_time,
                text: (*text).into(),
                roman: None,
                ruby: None,
            })
            .collect(),
        speaker: None,
        background: Vec::new(),
    }
}

pub(crate) fn start(
    client: &Client,
    directory: std::path::PathBuf,
) -> anyhow::Result<async_channel::Receiver<crate::actions::Action>> {
    let (actions, receiver) = async_channel::bounded(1);
    crate::native_probe::start(
        client.services.clone(),
        &client.workers,
        directory,
        actions,
        crate::native_probe::Metadata {
            state: client.state.clone(),
        },
    )?;
    Ok(receiver)
}
