//! Shared download admission and confirmed feature state; pages own their queries.
mod view;
use crate::service_adapter::Client;
use gpui_kit::*;
use std::sync::Arc;
use sumi_application::download::{DownloadSettings, DownloadTrack, Filter};
pub use view::DownloadsView;

const READ_SETTINGS: u8 = 1;
const READ_DOWNLOADS: u8 = 2;
const VERIFY_FILES: u8 = 4;

pub struct State {
    client: Arc<Client>,
    pub settings: DownloadSettings,
    pub active: usize,
    pub completed: Arc<std::collections::HashSet<sumi_application::TrackId>>,
    files_revision: u64,
    refresh_cancel: sumi_application::application::jobs::Cancellation,
    refresh: Option<Task<()>>,
    pending_reads: u8,
    enqueue: Option<Task<()>>,
    _settings_updates: Task<()>,
    _download_updates: Task<()>,
}
struct Owner(Entity<State>);
impl Global for Owner {}
pub fn init(client: Arc<Client>, cx: &mut App) {
    if cx.try_global::<Owner>().is_some() {
        return;
    }
    let entity = cx.new(|cx: &mut Context<State>| {
        let settings_updates = client.updates.subscribe(crate::updates::SETTINGS);
        let settings_task = crate::updates::observe(settings_updates, cx, |state, cx| {
            state.refresh(READ_SETTINGS, cx)
        });
        let download_updates = client.updates.subscribe(crate::updates::DOWNLOADS);
        let download_task = crate::updates::observe(download_updates, cx, |state, cx| {
            state.refresh(READ_DOWNLOADS, cx)
        });
        State {
            client,
            settings: DownloadSettings::default(),
            active: 0,
            completed: Default::default(),
            files_revision: 0,
            refresh_cancel: Default::default(),
            refresh: None,
            pending_reads: 0,
            enqueue: None,
            _settings_updates: settings_task,
            _download_updates: download_task,
        }
    });
    cx.set_global(Owner(entity.clone()));
    entity.update(cx, |state, cx| {
        state.refresh(READ_SETTINGS | READ_DOWNLOADS | VERIFY_FILES, cx)
    });
}
pub fn owner(cx: &App) -> Entity<State> {
    cx.global::<Owner>().0.clone()
}
pub fn enabled(cx: &App) -> bool {
    cx.try_global::<Owner>()
        .is_some_and(|s| s.0.read(cx).settings.enabled)
}
pub fn downloaded(id: sumi_application::TrackId, cx: &App) -> bool {
    cx.try_global::<Owner>()
        .is_some_and(|s| s.0.read(cx).settings.enabled && s.0.read(cx).completed.contains(&id))
}
pub fn has_completed_download(id: sumi_application::TrackId, cx: &App) -> bool {
    cx.try_global::<Owner>()
        .is_some_and(|s| s.0.read(cx).completed.contains(&id))
}
pub fn refresh_files(cx: &mut App) {
    owner(cx).update(cx, |state, cx| {
        state.refresh(READ_DOWNLOADS | VERIFY_FILES, cx)
    });
}
impl Drop for State {
    fn drop(&mut self) {
        self.refresh_cancel.cancel();
    }
}
impl State {
    fn refresh(&mut self, reads: u8, cx: &mut Context<Self>) {
        self.pending_reads |= reads;
        if self.refresh.is_some() {
            return;
        }
        let reads = std::mem::take(&mut self.pending_reads);
        let app = self.client.services.clone();
        self.refresh_cancel = Default::default();
        let cancel = self.refresh_cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let settings = if reads & READ_SETTINGS != 0 {
                let result = async { app.downloads().settings()?.result().await }.await;
                Some(result)
            } else {
                None
            };
            let downloads = if reads & READ_DOWNLOADS != 0 {
                let result = async {
                    let page = app
                        .downloads()
                        .page(Filter::Pending, 0, 1)?
                        .result()
                        .await?;
                    let completed = app
                        .downloads()
                        .downloaded_snapshot(reads & VERIFY_FILES != 0, cancel)?
                        .result()
                        .await?;
                    Ok::<_, sumi_application::application::AppError>((page.active, completed))
                }
                .await;
                Some(result)
            } else {
                None
            };
            (settings, downloads)
        });
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let (settings, downloads) = work.await;
            let _ = this.update(cx, |s, cx| {
                s.refresh = None;
                if let Some(Ok(settings)) = settings {
                    s.settings = settings;
                }
                if let Some(Ok((active, completed))) = downloads {
                    s.active = active;
                    if s.files_revision != completed.revision {
                        s.files_revision = completed.revision;
                        s.completed = completed.ids;
                    }
                }
                if s.pending_reads != 0 {
                    let pending_reads = std::mem::take(&mut s.pending_reads);
                    s.refresh(pending_reads, cx);
                }
                cx.notify();
            });
        }));
    }
    fn enqueue(
        &mut self,
        tracks: Vec<DownloadTrack>,
        quality: Option<sumi_application::stream_quality::QualityPreference>,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.enabled || self.enqueue.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            let mut total = sumi_application::download::Enqueued::default();
            for chunk in tracks.chunks(sumi_application::download::MAX_BATCH) {
                match async {
                    app.downloads()
                        .enqueue(chunk.to_vec(), quality)?
                        .result()
                        .await
                }
                .await
                {
                    Ok(result) => {
                        total.added += result.added;
                        total.existing += result.existing;
                    }
                    Err(error) => {
                        return Err(sumi_application::application::AppError::Failed(crate::tf!(
                            "downloads.added_tracks_later_batches_failed",
                            a0 = total.added,
                            error = error
                        )));
                    }
                }
            }
            Ok(total)
        });
        self.enqueue = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.enqueue = None;
                match result {
                    Ok(result) => crate::feedback::show(
                        crate::tm!(
                            "downloads.added_downloads_already_queued_or_downloaded",
                            a0 = result.added,
                            a1 = result.existing
                        ),
                        false,
                        cx,
                    ),
                    Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                }
                cx.notify();
            });
        }));
    }
}
pub fn track(entry: &sumi_application::application::catalog::CatalogTrack) -> DownloadTrack {
    let id = entry.id;
    DownloadTrack {
        track_id: id,
        title: entry.title.clone(),
        artist: entry.artist_names(),
        album: entry.album_name().to_owned(),
        cover_url: entry.artwork_url.clone(),
        duration_secs: entry.duration_secs,
        download_max_level: entry
            .ncm
            .as_ref()
            .and_then(|facts| facts.download_max_level),
        provider_metadata: entry.provider_metadata.clone(),
    }
}
pub fn enqueue(
    tracks: Vec<DownloadTrack>,
    quality: Option<sumi_application::stream_quality::QualityPreference>,
    cx: &mut App,
) {
    if tracks.is_empty() {
        return;
    }
    owner(cx).update(cx, |s, cx| s.enqueue(tracks, quality, cx));
}
pub fn menu(
    menu: crate::menu::Menu,
    entry: &sumi_application::application::catalog::CatalogTrack,
    cx: &App,
) -> crate::menu::Menu {
    menu_with(menu, entry, cx, |track, quality, cx| {
        enqueue(vec![track], quality, cx)
    })
}

pub fn menu_with(
    menu: crate::menu::Menu,
    entry: &sumi_application::application::catalog::CatalogTrack,
    cx: &App,
    handler: impl Fn(
        DownloadTrack,
        Option<sumi_application::stream_quality::QualityPreference>,
        &mut App,
    ) + Clone
    + 'static,
) -> crate::menu::Menu {
    if !enabled(cx) {
        return menu;
    }
    let track = track(entry);
    menu.item(
        crate::menu::MenuItem::new(crate::tr!("assets.download_song"))
            .icon(crate::assets::Icon::Download)
            .submenu(quality_menu_with(track, handler)),
    )
}

pub fn playback_track(playback: &crate::service_adapter::state::Playback) -> Option<DownloadTrack> {
    let track_id = playback.track_id?;
    Some(DownloadTrack {
        track_id,
        title: playback.title.clone(),
        artist: playback.artist.clone(),
        album: playback.album.clone(),
        cover_url: None,
        duration_secs: Some(playback.duration),
        download_max_level: None,
        provider_metadata: playback.provider_metadata.clone().unwrap_or_else(|| {
            sumi_application::track_metadata::ProviderTrackMetadata::for_track(track_id)
        }),
    })
}
pub fn quality_menu(track: DownloadTrack) -> crate::menu::Menu {
    quality_menu_with(track, |track, quality, cx| {
        enqueue(vec![track], quality, cx)
    })
}

pub fn quality_menu_with(
    track: DownloadTrack,
    handler: impl Fn(
        DownloadTrack,
        Option<sumi_application::stream_quality::QualityPreference>,
        &mut App,
    ) + Clone
    + 'static,
) -> crate::menu::Menu {
    let mut submenu = crate::menu::Menu::default();
    let default_track = track.clone();
    let default_handler = handler.clone();
    submenu = submenu.item(
        crate::menu::MenuItem::new(crate::tr!("downloads.follow_default"))
            .on_click(move |_, _, cx| default_handler(default_track.clone(), None, cx)),
    );
    for (level, label) in [
        (
            sumi_application::stream_quality::QualityPreference::Standard,
            crate::tr!("downloads.standard"),
        ),
        (
            sumi_application::stream_quality::QualityPreference::Higher,
            crate::tr!("downloads.high"),
        ),
        (
            sumi_application::stream_quality::QualityPreference::Exhigh,
            crate::tr!("downloads.very_high"),
        ),
        (
            sumi_application::stream_quality::QualityPreference::Lossless,
            crate::tr!("downloads.lossless"),
        ),
        (
            sumi_application::stream_quality::QualityPreference::Hires,
            "Hi-Res",
        ),
    ] {
        if !level.supports(track.track_id) || !level.allowed_by(track.download_max_level) {
            continue;
        }
        let track = track.clone();
        let handler = handler.clone();
        submenu = submenu.item(
            crate::menu::MenuItem::new(label)
                .on_click(move |_, _, cx| handler(track.clone(), Some(level), cx)),
        );
    }
    submenu
}

pub(crate) fn preference_label(
    quality: sumi_application::stream_quality::QualityPreference,
) -> &'static str {
    use sumi_application::stream_quality::QualityPreference as Q;
    match quality {
        Q::Standard => "LQ",
        Q::Higher => "SQ",
        Q::Exhigh => "HQ",
        Q::Lossless => "Lossless",
        Q::Hires => "Hi-Res",
        Q::NcmSurround => "Surround",
        Q::NcmSpatial => "Spatial",
        Q::NcmMaster => "Master",
    }
}

fn stream_quality_label(quality: sumi_application::stream_quality::StreamQuality) -> &'static str {
    use sumi_application::stream_quality::{NcmQuality as N, QqQuality as QQ, StreamQuality as Q};
    use sumi_application::track_metadata::KugouQuality as K;
    match quality {
        Q::Ncm(N::Standard) | Q::Qq(QQ::Aac) | Q::Kugou(K::K128) => "LQ",
        Q::Ncm(N::Higher) | Q::Qq(QQ::Mp3_128) => "SQ",
        Q::Ncm(N::Exhigh) | Q::Qq(QQ::Mp3_320) | Q::Kugou(K::K320) => "HQ",
        Q::Ncm(N::Lossless) | Q::Qq(QQ::Flac) | Q::Kugou(K::Flac) => "Lossless",
        Q::Ncm(N::Hires) | Q::Qq(QQ::HiRes) | Q::Kugou(K::Flac24) => "Hi-Res",
        Q::Ncm(N::Jyeffect) => "Surround",
        Q::Ncm(N::Sky) => "Spatial",
        Q::Ncm(N::Jymaster) => "Master",
    }
}

#[cfg(test)]
mod tests {
    use super::playback_track;
    use crate::service_adapter::state::Playback;
    use sumi_application::TrackId;
    use sumi_application::track_metadata::{KugouQuality, KugouQualityHash, ProviderTrackMetadata};

    #[test]
    fn playback_download_uses_the_current_provider_metadata() {
        let metadata = ProviderTrackMetadata::Kugou {
            album_audio_id: Some("audio-1".into()),
            album_id: Some("album-1".into()),
            quality_hashes: vec![KugouQualityHash {
                quality: KugouQuality::Flac,
                hash: [7; 16],
            }],
        };
        let playback = Playback {
            track_id: Some(TrackId::Kugou([1; 16])),
            provider_metadata: Some(metadata.clone()),
            ..Playback::default()
        };

        let track = playback_track(&playback).expect("online playback is downloadable");

        assert_eq!(track.track_id, TrackId::Kugou([1; 16]));
        assert_eq!(track.provider_metadata, metadata);
    }

    #[test]
    fn playback_download_defaults_metadata_from_its_provider_identity() {
        let playback = Playback {
            track_id: Some(TrackId::Qq(*b"001qvvgF38HVc4")),
            ..Playback::default()
        };

        let track = playback_track(&playback).expect("online playback is downloadable");

        assert_eq!(
            track.provider_metadata,
            ProviderTrackMetadata::Qq {
                numeric_song_id: None,
                media_mid: None,
            }
        );
    }
}
