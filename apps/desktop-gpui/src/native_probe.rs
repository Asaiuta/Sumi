//! Explicit measurement build only. Named kernel events wake an owned worker;
//! there is no socket, polling timer, fake player, or production transport path.
mod arguments;
mod commands;
pub(crate) mod fixtures;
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
use sumi_application::application::{AppServices, analysis::LibraryScanRequest};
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
                sumi_application::application::catalog::Provider::Ncm,
            ),
            ProbeRoute::OnlineArtist => {
                Self::ncm_collection(crate::online::data::DetailRoute::new(
                    crate::online::data::CollectionKind::Artist,
                    1,
                ))
            }
            ProbeRoute::OnlinePlaylist => {
                Self::ncm_collection(crate::online::data::DetailRoute::new(
                    crate::online::data::CollectionKind::Playlist,
                    78,
                ))
            }
            ProbeRoute::OnlineAlbum => Self::ncm_collection(crate::online::data::DetailRoute::new(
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
    DpiEvent {
        hwnd: usize,
        scale: f32,
    },
    AudioSettings {
        settings: Box<sumi_application::config::EngineSettingsUpdate>,
    },
    DownloadSettings {
        change: sumi_application::download::SettingsChange,
    },
    DownloadEnqueue {
        tracks: Vec<sumi_application::download::DownloadTrack>,
        quality: Option<sumi_application::stream_quality::QualityPreference>,
    },
    DownloadPage {
        filter: sumi_application::download::Filter,
        offset: usize,
        limit: usize,
    },
    DownloadAction {
        id: i64,
        action: sumi_application::download::Action,
    },
    DownloadClear,
    DownloadProgress,
    Diagnostics,
    Catalog,
    CatalogResolveStream {
        track_id: sumi_application::TrackId,
        provider_metadata: sumi_application::track_metadata::ProviderTrackMetadata,
        requested_level: Option<sumi_application::stream_quality::QualityPreference>,
    },
    CatalogLyrics {
        track_id: sumi_application::TrackId,
        provider_metadata: sumi_application::track_metadata::ProviderTrackMetadata,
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
        mode: sumi_application::application::analysis::library::LibraryScanMode,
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
    ScanStatus {
        task_id: u64,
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
        controls: sumi_application::application::playback::PlaybackSpeed,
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
    MotionSettings {
        seamless_transition: bool,
        route_transition: crate::preferences::RouteTransition,
        #[serde(default)]
        reduce_motion: bool,
        #[serde(default)]
        player_layout: Option<crate::preferences::PlayerLayout>,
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
    PlayerBarPresenceFixture {
        present: bool,
    },
    DesktopLyrics {
        open: bool,
    },
    DynamicIsland {
        open: bool,
        #[serde(default)]
        fixture: bool,
        #[serde(default)]
        transition: Option<crate::preferences::DynamicIslandTransition>,
        #[serde(default)]
        non_occlusive: Option<bool>,
        #[serde(default)]
        double_line: Option<bool>,
        #[serde(default)]
        show_translation: Option<bool>,
    },
    TaskbarLyrics {
        open: bool,
        #[serde(default)]
        motion_fixture: bool,
        #[serde(default)]
        auto_max_width: Option<bool>,
        #[serde(default)]
        auto_adjust_occupied_space: Option<bool>,
    },
    PlaybackSpeed {
        open: bool,
    },
    RowMenuFixture {
        route: String,
        artwork_key: String,
        #[serde(default)]
        owned: bool,
    },
    PlaybackTrackFixture {
        track_id: Option<u64>,
    },
    LocalThumbnailFixture {
        serial: u32,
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
/// Implemented only by feature-gated view adapters.
pub(crate) trait Content {
    /// `(loading, failed, populated)`
    fn content(&self, cx: &App) -> (bool, bool, bool);
}

pub(crate) fn content_state(view: &impl Content, cx: &App) -> &'static str {
    match view.content(cx) {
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
    // Inspection and preference-only actions must not create a Player refresh.
    if !matches!(
        &action,
        VisualAction::Inspect { .. } | VisualAction::MotionSettings { .. }
    ) {
        player.update(cx, |view, cx| view.dismiss_toolbox(window, cx));
    }
    let crate::shell::probe::ProbeViews {
        account,
        cloud,
        liked,
        search,
        online,
        daily,
    } = crate::shell::probe::views(shell.read(cx));
    match action {
        VisualAction::PlayerBarPresenceFixture { present } => {
            ensure!(
                std::env::var("HTTPS_PROXY").is_ok_and(|value| value == "http://127.0.0.1:9"),
                "bar presence fixture requires offline proxy"
            );
            player.update(cx, |view, cx| {
                crate::player::probe::bar_presence(view, present, cx)
            });
        }
        VisualAction::PlaybackSpeed { open } => player.update(cx, |view, cx| {
            crate::player::probe::speed(view, open, window, cx)
        }),
        VisualAction::RowMenuFixture {
            route,
            artwork_key,
            owned,
        } => {
            ensure!(
                std::env::var("HTTPS_PROXY").is_ok_and(|value| value == "http://127.0.0.1:9"),
                "row fixtures require offline proxy"
            );
            match route.as_str() {
                "cloud" => cloud
                    .context("cloud page has not been opened")?
                    .update(cx, |view, cx| {
                        crate::cloud::probe::row_menu(view, artwork_key, window, cx)
                    }),
                "liked" => liked
                    .context("liked page has not been opened")?
                    .update(cx, |view, cx| {
                        crate::liked::probe::row_menu(view, artwork_key, window, cx)
                    }),
                "online" => online
                    .context("online page has not been opened")?
                    .update(cx, |view, cx| {
                        crate::online::probe::row_menu(view, artwork_key, owned, window, cx)
                    }),
                "daily" => daily
                    .context("daily page has not been opened")?
                    .update(cx, |view, cx| {
                        crate::daily::probe::seed(view, artwork_key, cx)
                    }),
                _ => bail!("Unsupported row fixture route"),
            }
        }
        VisualAction::PlaybackTrackFixture { track_id } => {
            ensure!(
                std::env::var("HTTPS_PROXY").is_ok_and(|value| value == "http://127.0.0.1:9"),
                "playback track fixture requires offline proxy"
            );
            crate::shell::probe::publish_playback(shell.read(cx), track_id);
        }
        VisualAction::LocalThumbnailFixture { serial } => {
            return Ok(crate::shell::probe::request_audit_thumbnail(
                shell.read(cx),
                serial,
            ));
        }
        VisualAction::SearchResultsFixture { artwork_cache_keys } => search
            .context("search page has not been opened")?
            .update(cx, |view, cx| {
                crate::search::probe::results_fixture(view, artwork_cache_keys, cx)
            }),
        VisualAction::LoadMore => search
            .context("search page has not been opened")?
            .update(cx, crate::search::probe::load_more),
        VisualAction::ScrollResultsToEnd => search
            .context("search page has not been opened")?
            .update(cx, |view, cx| {
                crate::search::probe::scroll_results_to_end(view, window, cx)
            }),
        VisualAction::OnlineLoadMore => online
            .context("online page has not been opened")?
            .update(cx, crate::online::probe::load_more),
        VisualAction::Inspect { route } => {
            let mut state = crate::shell::probe::state(shell.read(cx), route, cx);
            state["search"] = search.as_ref().map_or(Value::Null, |view| {
                crate::search::probe::results(view.read(cx), cx)
            });
            let (full, queue) = crate::player::probe::surfaces(player.read(cx));
            let (volume_open, control_dragging, slider_dragging, volume_position) =
                crate::player::probe::volume(player.read(cx), cx);
            state["settings_category"] = crate::settings::probe::category(settings.read(cx)).into();
            state["settings_cache"] = crate::settings::probe::cache(settings.read(cx), cx);
            state["settings_audio"] = crate::settings::probe::audio(settings.read(cx), cx);
            state["menu"] = crate::menu::probe::snapshot(window, cx);
            state["scale_factor"] = window.scale_factor().into();
            state["image_effects"] = window.image_effect_stats().map(|s| json!({
                "generated": s.generated, "live_images": s.live_images,
                "live_output_bytes": s.live_output_bytes, "last_submission_us": s.last_submission_us,
                "source_uploads": s.source_uploads,
                "working_allocations": s.working_allocations,
                "kernel_builds": s.kernel_builds,
                "live_working_bytes": s.live_working_bytes,
            })).unwrap_or(Value::Null);
            state["feedback"] = crate::feedback::probe::snapshot(cx);
            state["full_player"] = full.into();
            state["player_shared_cover_active"] =
                crate::player::probe::shared_cover_active(player.read(cx)).into();
            state["player_shared_cover"] =
                crate::player::probe::shared_cover(player.read(cx)).unwrap_or(Value::Null);
            state["full_player_motion"] =
                crate::player::probe::full_player_motion().unwrap_or(Value::Null);
            state["player_layout_motion"] =
                crate::player::probe::layout_motion(player.read(cx)).unwrap_or(Value::Null);
            state["queue"] = queue.into();
            state["volume_popup_open"] = volume_open.into();
            state["volume_control_dragging"] = control_dragging.into();
            state["volume_slider_dragging"] = slider_dragging.into();
            state["volume_position"] = volume_position.into();
            state["desktop_lyrics_hwnd"] = crate::desktop_lyrics::probe::window(cx).into();
            state["dynamic_island_hwnd"] = crate::external_lyrics::island_hwnd(cx).into();
            state["dynamic_island"] = crate::external_lyrics::island_probe_state(cx);
            state["taskbar_lyrics"] = crate::external_lyrics::taskbar_probe_state(cx);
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
                "ncm" => sumi_application::application::catalog::Provider::Ncm,
                "qq" => sumi_application::application::catalog::Provider::Qq,
                "kugou" => sumi_application::application::catalog::Provider::Kugou,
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
            use sumi_application::application::catalog::{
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
                    crate::navigation::Route::catalog_collection(collection, albums),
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
        VisualAction::Account { open } => account.update(cx, |view, cx| {
            crate::account::probe::open(view, open, window, cx)
        }),
        VisualAction::CloudUpload { open } => cloud
            .context("cloud page has not been opened")?
            .update(cx, |view, cx| {
                crate::cloud::probe::upload(view, open, window, cx)
            }),
        VisualAction::LikedOnline => liked
            .context("liked page has not been opened")?
            .update(cx, |view, cx| {
                crate::liked::probe::select_online(view, window, cx)
            }),
        VisualAction::Settings { category } => {
            let category = crate::settings::probe::category_from_index(category)
                .context("Unknown settings category")?;
            settings.update(cx, |view, cx| view.open_category(category, window, cx))
        }
        VisualAction::Locale { locale } => {
            crate::preferences::change(cx, |preferences| preferences.locale = locale);
        }
        VisualAction::MotionSettings {
            seamless_transition,
            route_transition,
            reduce_motion,
            player_layout,
        } => {
            ensure!(
                std::env::var("HTTPS_PROXY").is_ok_and(|value| value == "http://127.0.0.1:9"),
                "motion fixtures require offline proxy"
            );
            crate::preferences::change(cx, |preferences| {
                preferences.seamless_transition = seamless_transition;
                preferences.route_transition = route_transition;
                preferences.reduce_motion = reduce_motion;
                if let Some(player_layout) = player_layout {
                    preferences.player_layout = player_layout;
                }
            });
        }
        VisualAction::MenuFixture { x, y } => crate::menu::probe::open(x, y, window, cx),
        VisualAction::FeedbackFixture { index } => crate::feedback::probe::report(index, cx),
        VisualAction::WindowVisibility { shown } => crate::actions::dispatch(
            if shown {
                crate::actions::Action::ShowWindow
            } else {
                crate::actions::Action::HideWindow
            },
            cx,
        ),
        VisualAction::Queue { open } => player.update(cx, |view, cx| {
            if crate::player::probe::surfaces(view).1 != open {
                view.toggle_queue(window, cx);
            }
        }),
        VisualAction::FullPlayer { open } => player.update(cx, |view, cx| {
            if crate::player::probe::surfaces(view).0 != open {
                view.show_player(open, window, cx);
            }
        }),
        VisualAction::DesktopLyrics { open } => {
            let enabled = cx
                .global::<crate::preferences::Preferences>()
                .desktop_lyric
                .enabled;
            if enabled != open {
                cx.defer(crate::external_lyrics::toggle_desktop);
            }
        }
        VisualAction::DynamicIsland {
            open,
            fixture,
            transition,
            non_occlusive,
            double_line,
            show_translation,
        } => {
            let client = cx.global::<crate::actions::Controller>().client.clone();
            if fixture {
                crate::service_adapter::probe::dynamic_island_lyrics(&client, open);
            }
            crate::preferences::change(cx, |p| {
                p.dynamic_island.enabled = open;
                if let Some(transition) = transition {
                    p.dynamic_island.transition = transition;
                }
                if let Some(non_occlusive) = non_occlusive {
                    p.dynamic_island.non_occlusive = non_occlusive;
                }
                if let Some(double_line) = double_line {
                    p.dynamic_island.double_line = double_line;
                }
                if let Some(show_translation) = show_translation {
                    p.dynamic_island.show_translation = show_translation;
                }
            });
            cx.defer(crate::external_lyrics::sync);
        }
        VisualAction::TaskbarLyrics {
            open,
            motion_fixture,
            auto_max_width,
            auto_adjust_occupied_space,
        } => {
            if auto_max_width.is_some() || auto_adjust_occupied_space.is_some() {
                crate::preferences::change(cx, |p| {
                    if let Some(value) = auto_max_width {
                        p.taskbar_lyric.auto_max_width = value;
                    }
                    if let Some(value) = auto_adjust_occupied_space {
                        p.taskbar_lyric.auto_adjust_occupied_space = value;
                    }
                });
            }
            return Ok(crate::external_lyrics::taskbar_probe_command(
                open,
                motion_fixture,
                cx,
            ));
        }
    }
    Ok(json!({}))
}

pub struct Metadata {
    pub state: crate::service_adapter::state::State,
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
                let result =
                    commands::execute(&app, &metadata, &actions, request.id, request.command);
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

/// Own the UI receiver for the application lifetime, outside product views/client state.
struct UiDriver {
    _task: gpui_kit::Task<()>,
}
impl gpui_kit::Global for UiDriver {}

pub(crate) fn connect(
    receiver: Option<async_channel::Receiver<crate::actions::Action>>,
    cx: &mut App,
) {
    let Some(receiver) = receiver else { return };
    let task = cx.spawn(async move |cx| {
        while let Ok(action) = receiver.recv().await {
            cx.update(|cx| crate::actions::dispatch(action, cx));
        }
    });
    cx.set_global(UiDriver { _task: task });
}
