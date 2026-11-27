//! Explicit measurement build only. Named kernel events wake an owned worker;
//! there is no socket, polling timer, fake player, or production transport path.
mod arguments;
pub use arguments::{arguments, no_activate_requested};

use anyhow::{Context, Result, bail, ensure};
use gpui_kit::{App, WeakEntity, Window};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Read,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc::Sender},
    time::Duration,
};
use sumi_app::application::{AppServices, analysis::LibraryScanRequest};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProbeRoute {
    Home,
    Daily,
    Library,
    Artists,
    Albums,
    Folders,
    Statistics,
    Liked,
    Favorites,
    Cloud,
    Downloads,
    MediaSources,
    Recent,
    FixtureArtist,
    FixtureArtistAlbums,
    FixtureAlbum,
    Search,
    OnlineArtist,
    OnlinePlaylist,
    OnlineAlbum,
}

impl From<ProbeRoute> for crate::navigation::Route {
    fn from(route: ProbeRoute) -> Self {
        match route {
            ProbeRoute::Home => Self::Home,
            ProbeRoute::Daily => Self::Daily,
            ProbeRoute::Library => Self::Library,
            ProbeRoute::Artists => Self::Artists,
            ProbeRoute::Albums => Self::Albums,
            ProbeRoute::Folders => Self::Folders,
            ProbeRoute::Statistics => Self::Statistics,
            ProbeRoute::Liked => Self::Liked,
            ProbeRoute::Favorites => Self::Favorites,
            ProbeRoute::Cloud => Self::Cloud,
            ProbeRoute::Downloads => Self::Downloads,
            ProbeRoute::MediaSources => Self::MediaSources,
            ProbeRoute::Recent => Self::Recent,
            ProbeRoute::FixtureArtist => Self::Artist("林雨声".into()),
            ProbeRoute::FixtureArtistAlbums => Self::ArtistAlbums("林雨声".into()),
            ProbeRoute::FixtureAlbum => Self::Album("夜行手记".into()),
            ProbeRoute::Search => Self::Search(
                "林雨声".into(),
                crate::ncm::Kind::Song,
                sumi_app::application::catalog::Provider::Ncm,
            ),
            ProbeRoute::OnlineArtist => Self::Online(crate::online::data::DetailRoute::new(
                crate::online::data::CollectionKind::Artist,
                1,
            )),
            ProbeRoute::OnlinePlaylist => Self::Online(crate::online::data::DetailRoute::new(
                crate::online::data::CollectionKind::Playlist,
                78,
            )),
            ProbeRoute::OnlineAlbum => Self::Online(crate::online::data::DetailRoute::new(
                crate::online::data::CollectionKind::Album,
                801,
            )),
        }
    }
}

struct Signal(HANDLE);
// SAFETY: Kernel event handles permit concurrent waits/signals. The Arc owners close
// each handle exactly once, after the worker has returned.
unsafe impl Send for Signal {}
unsafe impl Sync for Signal {}
impl Signal {
    fn create(name: Option<&str>) -> Result<Arc<Self>> {
        let wide = name.map(|name| name.encode_utf16().chain(Some(0)).collect::<Vec<_>>());
        // SAFETY: The optional UTF-16 name is terminated and lives through the call.
        let handle = unsafe {
            CreateEventW(
                std::ptr::null(),
                0,
                0,
                wide.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            )
        };
        ensure!(
            !handle.is_null(),
            "Create probe signal: {}",
            std::io::Error::last_os_error()
        );
        Ok(Arc::new(Self(handle)))
    }
    fn notify(&self) {
        // SAFETY: This Signal owns a live event handle for the duration of the call.
        unsafe {
            SetEvent(self.0);
        }
    }
}
impl Drop for Signal {
    fn drop(&mut self) {
        // SAFETY: The last Arc owner closes the handle exactly once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    command: Command,
}
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    State,
    Settings,
    AudioSettings {
        settings: Box<sumi_app::settings::PersistentSettingsUpdate>,
    },
    DownloadSettings {
        change: sumi_app::application::downloads::SettingsChange,
    },
    DownloadEnqueue {
        tracks: Vec<sumi_app::application::downloads::DownloadTrack>,
        quality: Option<String>,
    },
    DownloadPage {
        filter: sumi_app::application::downloads::Filter,
        offset: usize,
        limit: usize,
    },
    DownloadAction {
        id: i64,
        action: sumi_app::application::downloads::Action,
    },
    DownloadClear,
    DownloadProgress,
    Diagnostics,
    Catalog,
    CatalogLyrics {
        track_id: sumi_app::TrackId,
        provider_metadata: sumi_app::application::catalog::ProviderTrackMetadata,
        title: String,
        artist: Option<String>,
        duration_secs: Option<f64>,
    },
    LibraryRoots,
    WebdavSource {
        base_url: String,
    },
    ScanSettings {
        scan_on_startup: bool,
        watch_folders: bool,
    },
    Rescan {
        root_id: i64,
        mode: sumi_app::application::analysis::library::LibraryScanMode,
    },
    CancelScan {
        task_id: u64,
    },
    RemoveRoot {
        root_id: i64,
    },
    Lyrics,
    Scan {
        path: String,
    },
    Queue {
        media_ids: Vec<String>,
        start_media_id: String,
    },
    Visual {
        action: VisualAction,
    },
    VisualAccount {
        signed_in: bool,
    },
    VisualDownloadSettings,
    VisualPlaylist,
    QueueFixture {
        count: usize,
        current_path: String,
    },
    QueueSnapshot,
    StartQueueFrameMeasure,
    StopQueueFrameMeasure,
    Play,
    Pause,
    Seek {
        position: f64,
    },
    Speed {
        controls: sumi_app::application::playback::PlaybackSpeed,
    },
    AbLoop {
        a: f64,
        b: f64,
        enabled: bool,
    },
    Next,
    RenderCounts,
    ResetRenderCounts,
    OpenPlayer,
    ClosePlayer,
    Hide,
    Quit,
}

/// A main-window operation whose completion is acknowledged to the collector.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum VisualAction {
    Inspect {
        route: Option<ProbeRoute>,
    },
    Navigate {
        route: ProbeRoute,
    },
    NavigateSearch {
        keyword: String,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default, rename = "search_kind")]
        kind: Option<String>,
    },
    NavigateCollection {
        provider: String,
        #[serde(rename = "collection_kind")]
        kind: String,
        id: String,
        title: String,
        artwork_url: Option<String>,
        track_count: Option<u64>,
        #[serde(default)]
        album_count: Option<u64>,
        #[serde(default)]
        albums: bool,
    },
    NavigatePlaylist,
    Account {
        open: bool,
    },
    CloudUpload {
        open: bool,
    },
    LikedOnline,
    Settings {
        category: usize,
    },
    Locale {
        locale: crate::i18n::Locale,
    },
    MenuFixture {
        x: f32,
        y: f32,
    },
    FeedbackFixture {
        index: u8,
    },
    WindowVisibility {
        shown: bool,
    },
    Queue {
        open: bool,
    },
    FullPlayer {
        open: bool,
    },
    DesktopLyrics {
        open: bool,
    },
    PlaybackSpeed {
        open: bool,
    },
    SearchResultsFixture {
        artwork_cache_keys: std::collections::HashMap<String, String>,
    },
    LoadMore,
    ScrollResultsToEnd,
    OnlineLoadMore,
}

#[derive(Clone, Debug)]
pub(crate) struct UiRequest {
    id: u64,
    action: VisualAction,
}

type UiReply = Sender<Result<Value, String>>;
/// The worker has one request in flight; the id rejects a late answer to a timed-out one.
static UI_REPLY: Mutex<Option<(u64, UiReply)>> = Mutex::new(None);
static PLAYLIST: Mutex<Option<String>> = Mutex::new(None);
const PLAYLIST_NAME: &str = "本地探针歌单";

/// A routed view's data state, reported by `Inspect` so captures wait for settled content.
/// Views implement it through `probe_content!`.
pub(crate) trait Content {
    /// `(loading, failed, populated)`
    fn content(&self) -> (bool, bool, bool);
}

pub(crate) fn content_state(view: &impl Content) -> &'static str {
    match view.content() {
        (true, ..) => "loading",
        (_, true, _) => "error",
        (.., true) => "populated",
        _ => "empty",
    }
}

/// Runs a UI request inside the main window update and answers the waiting worker.
pub(crate) fn run_ui(
    request: UiRequest,
    shell: &WeakEntity<crate::shell::Shell>,
    settings: &WeakEntity<crate::settings::SettingsView>,
    player: &WeakEntity<crate::player::PlayerView>,
    window: &mut Window,
    cx: &mut App,
) {
    let result = visual(request.action, shell, settings, player, window, cx);
    let reply = UI_REPLY
        .lock()
        .expect("probe reply poisoned")
        .take_if(|(id, _)| *id == request.id);
    if let Some((_, reply)) = reply {
        let _ = reply.send(result.map_err(|error| format!("{error:#}")));
    }
}

fn visual(
    action: VisualAction,
    shell: &WeakEntity<crate::shell::Shell>,
    settings: &WeakEntity<crate::settings::SettingsView>,
    player: &WeakEntity<crate::player::PlayerView>,
    window: &mut Window,
    cx: &mut App,
) -> Result<Value> {
    let shell = shell.upgrade().context("Shell is closed")?;
    let settings = settings.upgrade().context("Settings are closed")?;
    let player = player.upgrade().context("Player is closed")?;
    // Inspection must preserve the very surfaces being measured.
    if !matches!(&action, VisualAction::Inspect { .. }) {
        player.update(cx, |view, cx| view.dismiss_toolbox(window, cx));
    }
    let crate::shell::ProbeViews {
        account,
        cloud,
        liked,
        search,
        online,
    } = shell.read(cx).probe_views();
    match action {
        VisualAction::PlaybackSpeed { open } => {
            player.update(cx, |view, cx| view.probe_speed(open, window, cx))
        }
        VisualAction::SearchResultsFixture { artwork_cache_keys } => search
            .update(cx, |view, cx| {
                view.probe_results_fixture(artwork_cache_keys, cx)
            }),
        VisualAction::LoadMore => search.update(cx, |view, cx| view.probe_load_more(cx)),
        VisualAction::ScrollResultsToEnd => {
            search.update(cx, |view, cx| view.probe_scroll_results_to_end(window, cx))
        }
        VisualAction::OnlineLoadMore => online.update(cx, |view, cx| view.probe_load_more(cx)),
        VisualAction::Inspect { route } => {
            let mut state = shell.read(cx).probe_state(route, cx);
            if state["route"]
                .as_str()
                .is_some_and(|route| route.starts_with("Search("))
            {
                state["search"] = search.read(cx).probe_results();
            }
            state["online"] = shell.read(cx).probe_online(cx);
            let (full, queue) = player.read(cx).probe_surfaces();
            state["settings_category"] = settings.read(cx).probe_category().into();
            state["settings_cache"] = settings.read(cx).probe_cache(cx);
            state["menu"] = crate::menu::probe::snapshot(window, cx);
            state["feedback"] = crate::feedback::probe_snapshot(cx);
            state["full_player"] = full.into();
            state["queue"] = queue.into();
            state["desktop_lyrics_hwnd"] = crate::desktop_lyrics::probe_window(cx).into();
            return Ok(state);
        }
        VisualAction::Navigate { route } => {
            shell.update(cx, |shell, cx| shell.navigate(route.into(), window, cx))
        }
        VisualAction::NavigateSearch {
            keyword,
            provider,
            kind,
        } => {
            let provider = match provider.as_deref().unwrap_or("ncm") {
                "ncm" => sumi_app::application::catalog::Provider::Ncm,
                "qq" => sumi_app::application::catalog::Provider::Qq,
                "kugou" => sumi_app::application::catalog::Provider::Kugou,
                _ => bail!("Unknown probe search provider"),
            };
            let kind = match kind.as_deref().unwrap_or("song") {
                "song" => crate::ncm::Kind::Song,
                "album" => crate::ncm::Kind::Album,
                "artist" => crate::ncm::Kind::Artist,
                "playlist" => crate::ncm::Kind::Playlist,
                _ => bail!("Unknown probe search kind"),
            };
            shell.update(cx, |shell, cx| {
                shell.navigate(
                    crate::navigation::Route::Search(keyword, kind, provider),
                    window,
                    cx,
                )
            })
        }
        VisualAction::NavigateCollection {
            provider,
            kind,
            id,
            title,
            artwork_url,
            track_count,
            album_count,
            albums,
        } => {
            use sumi_app::application::catalog::{
                CatalogCollection, CollectionId, CollectionKind, Provider,
            };
            let provider = match provider.as_str() {
                "ncm" => Provider::Ncm,
                "qq" => Provider::Qq,
                "kugou" => Provider::Kugou,
                _ => bail!("Unknown probe collection provider"),
            };
            let kind = match kind.as_str() {
                "album" => CollectionKind::Album,
                "artist" => CollectionKind::Artist,
                "playlist" => CollectionKind::Playlist,
                _ => bail!("Unknown probe collection kind"),
            };
            let collection = CatalogCollection {
                id: CollectionId::new(provider, kind, id)?,
                title,
                related_artists: Vec::new(),
                artwork_url,
                track_count,
                album_count,
            };
            shell.update(cx, |shell, cx| {
                shell.navigate(
                    crate::navigation::Route::CatalogCollection(collection, albums),
                    window,
                    cx,
                )
            })
        }
        VisualAction::NavigatePlaylist => {
            let playlist = PLAYLIST
                .lock()
                .expect("probe playlist poisoned")
                .clone()
                .context("Visual playlist fixture was not prepared")?;
            let route = crate::navigation::Route::Playlist(playlist);
            shell.update(cx, |shell, cx| shell.navigate(route, window, cx))
        }
        VisualAction::Account { open } => {
            account.update(cx, |view, cx| view.probe_open(open, window, cx))
        }
        VisualAction::CloudUpload { open } => {
            cloud.update(cx, |view, cx| view.probe_upload(open, window, cx))
        }
        VisualAction::LikedOnline => {
            liked.update(cx, |view, cx| view.probe_select_online(window, cx))
        }
        VisualAction::Settings { category } => {
            ensure!(
                category < crate::settings::category_count(),
                "Unknown settings category"
            );
            let category = crate::settings::Category::from_index(category)
                .context("Unknown settings category")?;
            settings.update(cx, |view, cx| view.open_category(category, window, cx))
        }
        VisualAction::Locale { locale } => {
            crate::preferences::change(cx, |preferences| preferences.locale = locale);
        }
        VisualAction::MenuFixture { x, y } => crate::menu::probe::open(x, y, window, cx),
        VisualAction::FeedbackFixture { index } => crate::feedback::probe_report(index, cx),
        VisualAction::WindowVisibility { shown } => crate::actions::dispatch(
            if shown {
                crate::actions::Action::ShowWindow
            } else {
                crate::actions::Action::HideWindow
            },
            cx,
        ),
        VisualAction::Queue { open } => player.update(cx, |view, cx| {
            if view.probe_surfaces().1 != open {
                view.toggle_queue(window, cx);
            }
        }),
        VisualAction::FullPlayer { open } => player.update(cx, |view, cx| {
            if view.probe_surfaces().0 != open {
                view.show_player(open, window, cx);
            }
        }),
        VisualAction::DesktopLyrics { open } => {
            let enabled = cx
                .global::<crate::preferences::Preferences>()
                .desktop_lyric
                .enabled;
            if enabled != open {
                crate::desktop_lyrics::toggle(cx);
            }
        }
    }
    Ok(json!({}))
}

pub struct Metadata {
    pub lyrics: Arc<std::sync::Mutex<crate::client::Lyrics>>,
    pub artwork: Arc<std::sync::Mutex<crate::client::Artwork>>,
}

fn execute(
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
        Command::VisualPlaylist => {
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
            json!({"playlist_id": playlist_id})
        }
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
        Command::CatalogLyrics {
            track_id,
            provider_metadata,
            title,
            artist,
            duration_secs,
        } => {
            let lyrics = app
                .catalog()
                .lyrics(
                    track_id,
                    Some(provider_metadata),
                    title,
                    artist,
                    duration_secs,
                    sumi_app::application::jobs::Cancellation::default(),
                )?
                .blocking_result()?;
            json!({
                "track_id": track_id,
                "line_count": lyrics.len(),
                "first_line": lyrics.first().map(|line| &line.text),
                "timed_lines": lyrics.iter().filter(|line| line.time.is_finite()).count(),
            })
        }
        Command::LibraryRoots => json!({
            "roots": app.library().roots()?.blocking_result()?,
            "tasks": app.analysis().tasks(Some(sumi_app::application::analysis::tasks::TaskKind::LibraryScan), 500)?.blocking_result()?,
            "settings": app.library().scan_settings()?.blocking_result()?,
        }),
        Command::WebdavSource { base_url } => {
            let source = app
                .webdav()
                .save(sumi_app::application::webdav::SaveSource {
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
            "settings": app.library().save_scan_settings(sumi_app::application::library::LibraryScanSettings { scan_on_startup, watch_folders })?.blocking_result()?,
        }),
        Command::Rescan { root_id, mode } => {
            json!({"task": app.analysis().rescan_library(root_id, mode)?.blocking_result()?})
        }
        Command::CancelScan { task_id } => {
            let canceled = app
                .analysis()
                .cancel(
                    task_id,
                    sumi_app::application::analysis::tasks::TaskKind::LibraryScan,
                )?
                .blocking_result()?;
            json!({"canceled": canceled == sumi_app::application::analysis::tasks::CancelResult::Canceled})
        }
        Command::RemoveRoot { root_id } => {
            app.library().delete_root(root_id)?.blocking_result()?;
            json!({"removed": root_id})
        }
        Command::Lyrics => {
            let lyrics = metadata
                .lyrics
                .lock()
                .expect("lyric snapshot poisoned")
                .clone();
            let artwork = metadata.artwork.lock().expect("artwork snapshot poisoned");
            json!({"lyrics": lyrics.lines, "source": lyrics.source, "format": lyrics.format,
                "track": lyrics.track, "revision": lyrics.revision, "error": lyrics.error.is_some(),
                "artwork_revision": artwork.revision, "artwork_bytes": artwork.bytes.len()})
        }
        Command::Scan { path } => {
            json!({"task": app.analysis().scan_library(LibraryScanRequest { path, display_name: None, source_key: None, mode: Default::default() })?.blocking_result()?})
        }
        Command::Queue {
            media_ids,
            start_media_id,
        } => {
            json!({"state": app.queue().replace_from_media(media_ids, Some(start_media_id))?.blocking_result()?.state})
        }
        Command::Visual { action } => {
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
            result?.map_err(anyhow::Error::msg)?
        }
        Command::VisualAccount { signed_in } => {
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
                        .save(sumi_app::app_database::NcmAccountUpsert {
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
            json!({"active_user_id": account.active_user_id})
        }
        Command::QueueFixture {
            count,
            current_path,
        } => {
            ensure!(
                (2..=10_000).contains(&count),
                "Queue fixture count must be between 2 and 10,000"
            );
            let sources = (0..count)
                .map(|index| sumi_app::application::queue::QueueSource {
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
            json!({"count": entries.len(), "current_entry_id": current_entry_id, "state": state})
        }
        Command::QueueSnapshot => {
            let entries = app.queue().entries()?.blocking_result()?;
            let head = entries
                .iter()
                .take(8)
                .map(|entry| {
                    json!({
                        "entry_id": entry.entry_id,
                        "source_path": entry.source_path,
                        "status": entry.status,
                    })
                })
                .collect::<Vec<_>>();
            json!({"count": entries.len(), "head": head})
        }
        Command::StartQueueFrameMeasure => {
            crate::render_probe::start_queue_frame_measure();
            json!({"started": true})
        }
        Command::StopQueueFrameMeasure => {
            let samples = crate::render_probe::stop_queue_frame_measure();
            let mut ordered = samples.clone();
            ordered.sort_unstable();
            let percentile = |percent| {
                ordered
                    .get((ordered.len().saturating_sub(1) * percent) / 100)
                    .copied()
            };
            json!({
                "sample_count": ordered.len(),
                "p50_us": percentile(50),
                "p95_us": percentile(95),
                "max_us": ordered.last().copied(),
                "frame_intervals_us": samples,
            })
        }
        Command::Play => json!({"state": app.playback().play()?.blocking_result()?}),
        Command::Pause => json!({"state": app.playback().pause()?.blocking_result()?}),
        Command::Seek { position } => {
            json!({"state": app.playback().seek(position)?.blocking_result()?})
        }
        Command::Speed { controls } => {
            json!({"state": app.playback().speed(controls)?.blocking_result()?})
        }
        Command::AbLoop { a, b, enabled } => {
            use sumi_app::application::playback::AbLoopAction;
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
            json!({"state": app.playback().update_ab_loop(generation, AbLoopAction::SetEnabled(enabled))?.blocking_result()?})
        }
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

pub fn directory_argument() -> Result<Option<PathBuf>> {
    Ok(arguments()?.directory)
}

pub fn start(
    app: AppServices,
    workers: &crate::workers::Workers,
    directory: PathBuf,
    actions: async_channel::Sender<crate::actions::Action>,
    metadata: Metadata,
) -> Result<()> {
    std::fs::create_dir(&directory).context("Create fresh measurement directory")?;
    let nonce = rand::random::<u64>();
    let request_name = format!("Local\\SumiProbeRequest-{}-{nonce}", std::process::id());
    let response_name = format!("Local\\SumiProbeResponse-{}-{nonce}", std::process::id());
    let request = Signal::create(Some(&request_name))?;
    let response = Signal::create(Some(&response_name))?;
    let cancel = Signal::create(None)?;
    let closing = cancel.clone();
    workers.on_shutdown(move || closing.notify());
    let ready_path = directory.join("ready.json");
    workers.spawn("sumi-measurement", move || {
        let run = || -> Result<()> {
            let signals = [cancel.0, request.0];
            loop {
                // SAFETY: Both Arc-owned events remain live until this worker returns.
                let result = unsafe { WaitForMultipleObjects(2, signals.as_ptr(), 0, INFINITE) };
                if result == WAIT_OBJECT_0 {
                    break;
                }
                if result != WAIT_OBJECT_0 + 1 {
                    bail!(
                        "Wait for measurement command: {}",
                        std::io::Error::last_os_error()
                    );
                }
                let mut bytes = Vec::new();
                std::fs::File::open(directory.join("request.json"))?
                    .take(65537)
                    .read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= 65536, "Measurement command too large");
                let request: Request = serde_json::from_slice(&bytes)?;
                let action = match &request.command {
                    Command::OpenPlayer => Some(crate::actions::Action::Shortcut(
                        crate::shortcuts::Action::OpenPlayer,
                    )),
                    Command::ClosePlayer => Some(crate::actions::Action::Shortcut(
                        crate::shortcuts::Action::ClosePlayer,
                    )),
                    Command::Hide => Some(crate::actions::Action::HideWindow),
                    Command::Quit => Some(crate::actions::Action::Quit),
                    _ => None,
                };
                let result = execute(&app, &metadata, &actions, request.id, request.command);
                let response_value = match result {
                    Ok(value) => json!({"id": request.id, "result": value}),
                    Err(error) => json!({"id": request.id, "error": error.to_string()}),
                };
                std::fs::write(
                    directory.join("response.json"),
                    serde_json::to_vec(&response_value)?,
                )?;
                response.notify();
                if let Some(action) = action {
                    actions
                        .try_send(action)
                        .context("Enqueue measured desktop action")?;
                }
            }
            Ok(())
        };
        if let Err(error) = run() {
            log::error!("Native measurement worker: {error:#}");
        }
    })?;
    std::fs::write(
        ready_path,
        serde_json::to_vec(&json!({
            "protocol": 1,
            "pid": std::process::id(),
            "no_activate": no_activate_requested(),
            "request_event": request_name,
            "response_event": response_name,
        }))?,
    )?;
    Ok(())
}
