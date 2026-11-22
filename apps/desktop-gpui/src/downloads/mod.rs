//! Shared download admission and confirmed feature state; pages own their queries.
mod view;
use crate::client::Client;
use gpui_kit::*;
use lyne_app::application::downloads::{DownloadSettings, DownloadTrack, Filter};
use std::sync::Arc;
pub use view::DownloadsView;

pub struct State {
    client: Arc<Client>,
    pub settings: DownloadSettings,
    pub active: usize,
    pub completed: std::collections::HashSet<lyne_app::TrackId>,
    refresh: Option<Task<()>>,
    again: bool,
    enqueue: Option<Task<()>>,
    _updates: Task<()>,
}
struct Owner(Entity<State>);
impl Global for Owner {}
pub fn init(client: Arc<Client>, cx: &mut App) {
    if cx.try_global::<Owner>().is_some() {
        return;
    }
    let entity = cx.new(|cx: &mut Context<State>| {
        let updates = client
            .updates
            .subscribe(crate::updates::SETTINGS | crate::updates::DOWNLOADS);
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this.update(cx, |s, cx| s.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        State {
            client,
            settings: DownloadSettings::default(),
            active: 0,
            completed: Default::default(),
            refresh: None,
            again: false,
            enqueue: None,
            _updates: task,
        }
    });
    cx.set_global(Owner(entity.clone()));
    entity.update(cx, |s, cx| s.refresh(cx));
}
pub fn owner(cx: &App) -> Entity<State> {
    cx.global::<Owner>().0.clone()
}
pub fn enabled(cx: &App) -> bool {
    cx.try_global::<Owner>()
        .is_some_and(|s| s.0.read(cx).settings.enabled)
}
pub fn downloaded(id: lyne_app::TrackId, cx: &App) -> bool {
    cx.try_global::<Owner>()
        .is_some_and(|s| s.0.read(cx).settings.enabled && s.0.read(cx).completed.contains(&id))
}
impl State {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_some() {
            self.again = true;
            return;
        }
        self.again = false;
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            let settings = app.downloads().settings()?.result().await?;
            let page = app
                .downloads()
                .page(Filter::Pending, 0, 1)?
                .result()
                .await?;
            let completed = app.downloads().downloaded_ids()?.result().await?;
            Ok::<_, lyne_app::application::AppError>((settings, page.active, completed))
        });
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.refresh = None;
                if let Ok((settings, active, completed)) = result {
                    s.settings = settings;
                    s.active = active;
                    s.completed = completed.into_iter().collect();
                }
                if s.again {
                    s.refresh(cx);
                }
                cx.notify();
            });
        }));
    }
    fn enqueue(
        &mut self,
        tracks: Vec<DownloadTrack>,
        quality: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.enabled || self.enqueue.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            let mut total = lyne_app::application::downloads::Enqueued::default();
            for chunk in tracks.chunks(lyne_app::application::downloads::MAX_BATCH) {
                match async {
                    app.downloads()
                        .enqueue(chunk.to_vec(), quality.clone())?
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
                        return Err(lyne_app::application::AppError::Failed(crate::tf!(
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
pub fn track(entry: &lyne_app::application::ncm::browse::Entry) -> Option<DownloadTrack> {
    let id = entry.id.track()?;
    (id.provider() == "ncm").then(|| DownloadTrack {
        track_id: id,
        title: entry.name.clone(),
        artist: entry.artist.clone(),
        album: entry.album.clone(),
        cover_url: entry.cover.clone(),
        duration_secs: Some(entry.duration),
        download_max_level: entry.download_max_level.clone(),
    })
}
pub fn enqueue(tracks: Vec<DownloadTrack>, quality: Option<String>, cx: &mut App) {
    if tracks.is_empty() {
        return;
    }
    owner(cx).update(cx, |s, cx| s.enqueue(tracks, quality, cx));
}
pub fn menu(
    menu: crate::menu::Menu,
    entry: &lyne_app::application::ncm::browse::Entry,
    cx: &App,
) -> crate::menu::Menu {
    if !enabled(cx) {
        return menu;
    }
    let Some(track) = track(entry) else {
        return menu;
    };
    menu.item(
        crate::menu::MenuItem::new(crate::tr!("assets.download_song")).submenu(quality_menu(track)),
    )
}

pub fn playback_track(playback: &crate::model::Playback) -> Option<DownloadTrack> {
    let track_id = playback.track_id.filter(|id| id.provider() == "ncm")?;
    Some(DownloadTrack {
        track_id,
        title: playback.title.clone(),
        artist: playback.artist.clone(),
        album: playback.album.clone(),
        cover_url: None,
        duration_secs: Some(playback.duration),
        download_max_level: None,
    })
}
pub fn quality_menu(track: DownloadTrack) -> crate::menu::Menu {
    let mut submenu = crate::menu::Menu::default();
    let default_track = track.clone();
    submenu = submenu.item(
        crate::menu::MenuItem::new(crate::tr!("downloads.follow_default"))
            .on_click(move |_, _, cx| enqueue(vec![default_track.clone()], None, cx)),
    );
    for (level, label) in [
        ("standard", crate::tr!("downloads.standard")),
        ("higher", crate::tr!("downloads.high")),
        ("exhigh", crate::tr!("downloads.very_high")),
        ("lossless", crate::tr!("downloads.lossless")),
        ("hires", "Hi-Res"),
    ] {
        if !lyne_app::application::downloads::quality_allowed(
            level,
            track.download_max_level.as_deref(),
        ) {
            continue;
        }
        let track = track.clone();
        submenu =
            submenu
                .item(crate::menu::MenuItem::new(label).on_click(move |_, _, cx| {
                    enqueue(vec![track.clone()], Some(level.into()), cx)
                }));
    }
    submenu
}
