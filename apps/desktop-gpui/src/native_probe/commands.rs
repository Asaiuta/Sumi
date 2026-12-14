use super::*;

pub(super) fn execute(
    app: &AppServices,
    metadata: &Metadata,
    actions: &async_channel::Sender<crate::actions::Action>,
    id: u64,
    command: Command,
) -> Result<Value> {
    Ok(match command {
        Command::State => json!({"state": app.playback().snapshot()?.blocking_result()?}),
        Command::Settings => json!({"settings": app.settings().snapshot()?.blocking_result()?}),
        Command::VisualDownloadSettings => {
            json!({"settings": app.downloads().settings()?.blocking_result()?})
        }
        Command::VisualPlaylist => visual_playlist(app)?,
        Command::DownloadSettings { change } => {
            json!({"settings": app.downloads().change_settings(change)?.blocking_result()?})
        }
        Command::DownloadEnqueue { tracks, quality } => {
            json!({"enqueued": app.downloads().enqueue(tracks, quality)?.blocking_result()?})
        }
        Command::DownloadPage {
            filter,
            offset,
            limit,
        } => json!({"page": app.downloads().page(filter, offset, limit)?.blocking_result()?}),
        Command::DownloadAction { id, action } => {
            app.downloads().action(id, action)?.blocking_result()?;
            json!({"ok":true})
        }
        Command::DownloadClear => {
            app.downloads().clear_completed()?.blocking_result()?;
            json!({"ok":true})
        }
        Command::DownloadProgress => json!({"progress":app.downloads().progress()?}),
        Command::DpiEvent { hwnd, scale } => dpi_event(hwnd, scale)?,
        Command::RenderCounts => json!({"render_counts": crate::render_probe::snapshot()}),
        Command::ResetRenderCounts => {
            crate::render_probe::reset();
            json!({"reset": true})
        }
        Command::OpenPlayer | Command::ClosePlayer | Command::Hide | Command::Quit => {
            json!({"accepted": true})
        }
        Command::Diagnostics => {
            json!({"diagnostics": app.diagnostics().snapshot()?.blocking_result()?})
        }
        Command::Catalog => json!({"tracks": app.library().catalog()?.blocking_result()?.tracks}),
        Command::CatalogResolveStream {
            track_id,
            provider_metadata,
            requested_level,
        } => catalog_stream(app, track_id, provider_metadata, requested_level)?,
        Command::CatalogLyrics {
            track_id,
            provider_metadata,
            title,
            artist,
            duration_secs,
        } => catalog_lyrics(
            app,
            track_id,
            provider_metadata,
            title,
            artist,
            duration_secs,
        )?,
        Command::LibraryRoots => json!({
            "roots": app.library().roots()?.blocking_result()?,
            "tasks": app.analysis().tasks(Some(sumi_application::application::analysis::tasks::TaskKind::LibraryScan), 500)?.blocking_result()?,
            "settings": app.library().scan_settings()?.blocking_result()?,
        }),
        Command::WebdavSource { base_url } => {
            let source = app
                .webdav()
                .save(sumi_application::application::webdav::SaveSource {
                    source_key: "fixture".into(),
                    display_name: Some("WebDAV fixture".into()),
                    base_url,
                    username: None,
                    password: None,
                    make_default: true,
                })?
                .blocking_result()?;
            json!({"source": source})
        }
        Command::ScanSettings {
            scan_on_startup,
            watch_folders,
        } => json!({
            "settings": app.library().save_scan_settings(sumi_application::application::library::LibraryScanSettings { scan_on_startup, watch_folders })?.blocking_result()?,
        }),
        Command::Rescan { root_id, mode } => {
            json!({"task": app.analysis().rescan_library(root_id, mode)?.blocking_result()?})
        }
        Command::CancelScan { task_id } => {
            let canceled = app
                .analysis()
                .cancel(
                    task_id,
                    sumi_application::application::analysis::tasks::TaskKind::LibraryScan,
                )?
                .blocking_result()?;
            json!({"canceled": canceled == sumi_application::application::analysis::tasks::CancelResult::Canceled})
        }
        Command::RemoveRoot { root_id } => {
            app.library().delete_root(root_id)?.blocking_result()?;
            json!({"removed": root_id})
        }
        Command::Lyrics => {
            let snapshot = metadata.state.snapshot();
            let lyrics = &snapshot.lyrics;
            let artwork = &snapshot.artwork;
            json!({"lyrics": lyrics.lines, "source": lyrics.source, "format": lyrics.format,
                "track": lyrics.track, "revision": lyrics.revision, "error": lyrics.error.is_some(),
                "artwork_revision": artwork.revision, "artwork_bytes": artwork.bytes.len()})
        }
        Command::Scan { path } => {
            json!({"task": app.analysis().scan_library(LibraryScanRequest { path, display_name: None, source_key: None, mode: Default::default() })?.blocking_result()?})
        }
        Command::ScanStatus { task_id } => {
            let task = app
                .analysis()
                .task(
                    task_id,
                    sumi_application::application::analysis::tasks::TaskKind::LibraryScan,
                )?
                .blocking_result()?;
            json!({"task": task})
        }
        Command::Queue {
            media_ids,
            start_media_id,
        } => {
            json!({"state": app.queue().replace_from_media(media_ids, Some(start_media_id))?.blocking_result()?.state})
        }
        Command::Visual { action } => visual(actions, id, action)?,
        Command::VisualAccount { signed_in } => visual_account(app, signed_in)?,
        Command::QueueFixture {
            count,
            current_path,
        } => queue_fixture(app, count, current_path)?,
        Command::QueueSnapshot => queue_snapshot(app)?,
        Command::StartQueueFrameMeasure => {
            crate::render_probe::start_queue_frame_measure();
            json!({"started": true})
        }
        Command::StopQueueFrameMeasure => queue_frame_measure()?,
        Command::Play => json!({"state": app.playback().play()?.blocking_result()?}),
        Command::Pause => json!({"state": app.playback().pause()?.blocking_result()?}),
        Command::Seek { position } => {
            json!({"state": app.playback().seek(position)?.blocking_result()?})
        }
        Command::Speed { controls } => {
            json!({"state": app.playback().speed(controls)?.blocking_result()?})
        }
        Command::AbLoop { a, b, enabled } => ab_loop(app, a, b, enabled)?,
        Command::AudioSettings { settings } => {
            let result = app
                .settings()
                .commit(*settings, None, None)?
                .blocking_result()?;
            json!({"settings": result.map_err(|error| anyhow::anyhow!("{error:?}"))?})
        }
        Command::Next => {
            let result = app.queue().next()?.blocking_result()?;
            json!({"state": result.snapshot, "from_preload": result.from_preload})
        }
    })
}

fn visual_playlist(app: &AppServices) -> Result<Value> {
    let library = app.library();
    let existing = library
        .playlists()?
        .blocking_result()?
        .into_iter()
        .find(|playlist| playlist.name == PLAYLIST_NAME);
    let playlist_id = match existing {
        Some(playlist) => playlist.playlist_id,
        None => {
            let playlist_id = library
                .create_playlist(PLAYLIST_NAME.into(), Some("GPUI visual fixture".into()))?
                .blocking_result()?
                .playlist_id;
            let catalog = library.catalog()?.blocking_result()?;
            let media_ids = catalog
                .tracks
                .iter()
                .take(6)
                .map(|track| track.media_id.clone())
                .collect::<Vec<_>>();
            if !media_ids.is_empty() {
                library
                    .add_playlist_items(playlist_id.clone(), media_ids)?
                    .blocking_result()?;
            }
            playlist_id
        }
    };
    *PLAYLIST.lock().expect("probe playlist poisoned") = Some(playlist_id.clone());
    Ok(json!({"playlist_id": playlist_id}))
}

fn dpi_event(hwnd: usize, scale: f32) -> Result<Value> {
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::WindowsAndMessaging::{
            GetClientRect, GetWindowRect, GetWindowThreadProcessId, SendMessageW, WM_DPICHANGED,
        },
    };
    anyhow::ensure!([1., 1.25, 1.5].contains(&scale), "Unsupported probe DPI");
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    let mut owner = 0;
    let mut outer = RECT::default();
    let mut client = RECT::default();
    // Run on the probe worker, outside GPUI borrows. This same-process
    // event keeps RECT alive through synchronous delivery to the UI thread.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut owner);
        anyhow::ensure!(owner == std::process::id(), "Probe must own the window");
        anyhow::ensure!(GetWindowRect(hwnd, &mut outer) != 0, "Read window bounds");
        anyhow::ensure!(GetClientRect(hwnd, &mut client) != 0, "Read client bounds");
        outer.right += (1000. * scale).round() as i32 - client.right;
        outer.bottom += (700. * scale).round() as i32 - client.bottom;
        let dpi = (96. * scale).round() as usize;
        SendMessageW(
            hwnd,
            WM_DPICHANGED,
            dpi | (dpi << 16),
            &outer as *const RECT as isize,
        );
    }
    Ok(json!({"simulated_dpi_event":true,"scale":scale}))
}

fn visual(
    actions: &async_channel::Sender<crate::actions::Action>,
    id: u64,
    action: VisualAction,
) -> Result<Value> {
    let (reply, receiver) = std::sync::mpsc::channel();
    *UI_REPLY.lock().expect("probe reply poisoned") = Some((id, reply));
    let result = actions
        .try_send(crate::actions::Action::Probe(UiRequest { id, action }))
        .context("Enqueue UI probe action")
        .and_then(|()| {
            receiver
                .recv_timeout(Duration::from_secs(3))
                .context("Wait for the UI probe action")
        });
    UI_REPLY.lock().expect("probe reply poisoned").take();
    result?.map_err(anyhow::Error::msg)
}

fn visual_account(app: &AppServices, signed_in: bool) -> Result<Value> {
    let proxy = "http://127.0.0.1:9";
    ensure!(
        [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy"
        ]
        .iter()
        .all(|name| std::env::var(name).as_deref() == Ok(proxy)),
        "Visual accounts require the offline probe proxy"
    );
    ensure!(
        ["NO_PROXY", "no_proxy"]
            .iter()
            .all(|name| std::env::var(name).as_deref() == Ok("")),
        "Visual accounts require an empty proxy bypass list"
    );
    let accounts = app.accounts();
    let account = if signed_in {
        let snapshot = accounts.snapshot()?.blocking_result()?;
        if snapshot.active_user_id.is_none() {
            accounts
                .save(sumi_application::app_database::NcmAccountUpsert {
                    user_id: 7,
                    nickname: Some("Local fixture".into()),
                    avatar_url: None,
                    cookie: "MUSIC_U=visual-fixture".into(),
                    vip_type: None,
                    level: None,
                    signin_at_ms: None,
                })?
                .blocking_result()?
        } else {
            snapshot
        }
    } else {
        accounts.clear()?.blocking_result()?
    };
    Ok(json!({"active_user_id": account.active_user_id}))
}

fn queue_fixture(app: &AppServices, count: usize, current_path: String) -> Result<Value> {
    ensure!(
        (2..=10_000).contains(&count),
        "Queue fixture count must be between 2 and 10,000"
    );
    let sources = (0..count)
        .map(|index| sumi_application::application::queue::QueueSource {
            path: if index == 0 {
                current_path.clone()
            } else {
                format!("https://queue-fixture.invalid/track-{index:05}.mp3")
            },
            source_key: None,
        })
        .collect();
    app.queue().replace(sources)?.blocking_result()?;
    let entries = app.queue().entries()?.blocking_result()?;
    let first = entries.first().context("Queue fixture is empty")?;
    let current_entry_id = first.entry_id;
    let state = app
        .queue()
        .play(Some(current_entry_id), None)?
        .blocking_result()?;
    app.playback().pause()?.blocking_result()?;
    Ok(json!({"count": entries.len(), "current_entry_id": current_entry_id, "state": state}))
}

fn queue_snapshot(app: &AppServices) -> Result<Value> {
    let entries = app.queue().entries()?.blocking_result()?;
    let head = entries
        .iter()
        .take(8)
        .map(|entry| {
            json!({
                "entry_id": entry.entry_id,
                "source": entry.source,
                "status": entry.status,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"count": entries.len(), "head": head}))
}

fn queue_frame_measure() -> Result<Value> {
    let samples = crate::render_probe::stop_queue_frame_measure();
    let mut ordered = samples.clone();
    ordered.sort_unstable();
    let percentile = |percent| {
        ordered
            .get((ordered.len().saturating_sub(1) * percent) / 100)
            .copied()
    };
    Ok(json!({
        "sample_count": ordered.len(),
        "p50_us": percentile(50),
        "p95_us": percentile(95),
        "max_us": ordered.last().copied(),
        "frame_intervals_us": samples,
    }))
}

fn ab_loop(app: &AppServices, a: f64, b: f64, enabled: bool) -> Result<Value> {
    use sumi_application::application::playback::AbLoopAction;
    let generation = app
        .playback()
        .snapshot()?
        .blocking_result()?
        .ab_loop
        .generation;
    app.playback()
        .update_ab_loop(generation, AbLoopAction::SetA(a))?
        .blocking_result()?;
    app.playback()
        .update_ab_loop(generation, AbLoopAction::SetB(b))?
        .blocking_result()?;
    Ok(
        json!({"state": app.playback().update_ab_loop(generation, AbLoopAction::SetEnabled(enabled))?.blocking_result()?}),
    )
}

fn catalog_stream(
    app: &AppServices,
    track_id: sumi_application::TrackId,
    provider_metadata: sumi_application::track_metadata::ProviderTrackMetadata,
    requested_level: Option<sumi_application::stream_quality::QualityPreference>,
) -> Result<Value> {
    let stream = app
        .public_catalog()
        .resolve_stream(
            track_id,
            Some(provider_metadata),
            requested_level,
            sumi_application::application::jobs::Cancellation::default(),
        )?
        .blocking_result()?;
    Ok(json!({
        "track_id": stream.track_id,
        "quality": stream.quality,
        "host": stream.host,
    }))
}

fn catalog_lyrics(
    app: &AppServices,
    track_id: sumi_application::TrackId,
    provider_metadata: sumi_application::track_metadata::ProviderTrackMetadata,
    title: String,
    artist: Option<String>,
    duration_secs: Option<f64>,
) -> Result<Value> {
    let payload = app
        .public_catalog()
        .lyrics(
            sumi_application::application::catalog::CatalogLyricsRequest {
                track_id,
                metadata: Some(provider_metadata),
                title,
                artist,
                duration_secs,
                format_order:
                    sumi_application::application::lyrics::OnlineLyricFormat::default_order(),
            },
            sumi_application::application::jobs::Cancellation::default(),
        )?
        .blocking_result()?;
    let lyrics = payload.lines;
    Ok(json!({
        "track_id": track_id,
        "format": payload.format,
        "translated_lines": lyrics.iter().filter(|line| line.translated.is_some()).count(),
        "word_timed_lines": lyrics.iter().filter(|line| line.words.as_ref().is_some_and(|words| !words.is_empty())).count(),
        "line_count": lyrics.len(),
        "first_line": lyrics.first().map(|line| &line.text),
        "timed_lines": lyrics.iter().filter(|line| line.time.is_finite()).count(),
    }))
}

#[cfg(test)]
mod tests {
    use super::super::Command;

    #[test]
    fn scan_status_deserializes_a_typed_task_identity() {
        let command: Command =
            serde_json::from_str(r#"{"operation":"scan_status","task_id":17}"#).unwrap();
        assert!(matches!(command, Command::ScanStatus { task_id: 17 }));
        assert!(
            serde_json::from_str::<Command>(r#"{"operation":"scan_status","task_id":"17"}"#)
                .is_err()
        );
    }
}
