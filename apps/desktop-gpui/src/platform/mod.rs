//! One foreground owner for native integration. Win32 calls run outside GPUI borrows.
#[cfg(windows)]
mod display_request;
pub mod hotkeys;
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod orpheus;
mod paths;
#[cfg(windows)]
mod popup;
#[cfg(windows)]
mod smtc;
#[cfg(windows)]
mod taskbar;
#[cfg(windows)]
mod taskbar_preview;
#[cfg(windows)]
mod tray;

pub(crate) use paths::data_directory;
pub(crate) const HAS_WASAPI_EXCLUSIVE_OUTPUT: bool =
    sumi_application::player::SUPPORTS_WASAPI_EXCLUSIVE_OUTPUT;

#[cfg(windows)]
pub(crate) use native::configure_borderless_popup;

use crate::{actions, service_adapter::Client};
use gpui_kit::*;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(windows)]
pub(crate) fn win32_window_handle(
    window: &Window,
) -> anyhow::Result<raw_window_handle::Win32WindowHandle> {
    use raw_window_handle::RawWindowHandle;

    let handle = raw_window_handle::HasWindowHandle::window_handle(window)
        .map_err(|error| anyhow::anyhow!("Cannot borrow GPUI window handle: {error}"))?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(handle),
        _ => anyhow::bail!("GPUI window does not expose a Win32 HWND"),
    }
}

/// A non-client tracking change can clear GPUI's hover flag within the same HWND.
#[cfg(windows)]
pub(crate) fn cursor_left_client(window: &Window) -> bool {
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::{PtInRect, ScreenToClient},
        UI::WindowsAndMessaging::{GetClientRect, GetCursorPos},
    };

    let Ok(handle) = win32_window_handle(window) else {
        return false;
    };
    let hwnd = handle.hwnd.get() as _;
    let mut cursor = POINT::default();
    let mut bounds = RECT::default();
    // SAFETY: the window owns this HWND during the call and all out-pointers are live.
    unsafe {
        GetCursorPos(&mut cursor) != 0
            && ScreenToClient(hwnd, &mut cursor) != 0
            && GetClientRect(hwnd, &mut bounds) != 0
            && PtInRect(&bounds, cursor) == 0
    }
}

pub enum Request {
    Show(Option<actions::Action>),
    Hide,
    Quit,
}

pub fn set_orpheus_protocol_enabled(enabled: bool) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        orpheus::set_enabled(enabled)
    }
    #[cfg(not(windows))]
    {
        if enabled {
            anyhow::bail!("Orpheus protocol registration is available only on Windows")
        }
        Ok(())
    }
}

#[cfg(windows)]
const REFRESH_TITLE: u8 = 1 << 0;
#[cfg(windows)]
const REFRESH_MEDIA: u8 = 1 << 1;
#[cfg(windows)]
const REFRESH_HOTKEYS: u8 = 1 << 2;
#[cfg(windows)]
const REFRESH_PREVIEW: u8 = 1 << 3;

enum Message {
    Request(Request),
    #[cfg(windows)]
    Native(native::Event),
    #[cfg(windows)]
    CoverDecoded {
        generation: u64,
        key: taskbar_preview::Key,
        pixels: anyhow::Result<image::RgbaImage>,
    },
    #[cfg(windows)]
    ProbeShortcut {
        generation: u64,
        binding: crate::shortcuts::Binding,
        reply: async_channel::Sender<Result<(), hotkeys::Failure>>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Ready,
    Quitting,
}

#[cfg(windows)]
struct RefreshState {
    dirty: AtomicU8,
    wake: async_channel::Sender<()>,
}

#[cfg(windows)]
impl RefreshState {
    fn channel() -> (Arc<Self>, async_channel::Receiver<()>) {
        let (wake, receiver) = async_channel::bounded(1);
        (
            Arc::new(Self {
                dirty: AtomicU8::new(0),
                wake,
            }),
            receiver,
        )
    }

    fn refresh(&self, dirty: u8) -> bool {
        // Publish before waking. A full wake queue already guarantees a future drain.
        self.dirty.fetch_or(dirty, Ordering::Release);
        match self.wake.try_send(()) {
            Ok(()) | Err(async_channel::TrySendError::Full(_)) => true,
            Err(async_channel::TrySendError::Closed(_)) => false,
        }
    }

    fn take_refreshes(&self) -> u8 {
        self.dirty.swap(0, Ordering::AcqRel)
    }
}

#[cfg(all(test, windows))]
mod refresh_tests {
    use super::{Message, REFRESH_HOTKEYS, REFRESH_MEDIA, REFRESH_TITLE, RefreshState, Request};

    #[test]
    fn refresh_flags_coalesce_into_one_bounded_wake() {
        let (sender, refreshes) = RefreshState::channel();

        assert!(sender.refresh(REFRESH_TITLE));
        assert!(sender.refresh(REFRESH_MEDIA));
        assert_eq!(refreshes.try_recv(), Ok(()));
        assert_eq!(
            refreshes.try_recv(),
            Err(async_channel::TryRecvError::Empty)
        );
        assert_eq!(sender.take_refreshes(), REFRESH_TITLE | REFRESH_MEDIA);
    }

    #[test]
    fn a_full_message_queue_does_not_block_a_refresh() {
        let (requests, messages) = async_channel::bounded(1);
        let (sender, refreshes) = RefreshState::channel();

        requests.try_send(Message::Request(Request::Hide)).unwrap();
        assert!(sender.refresh(REFRESH_HOTKEYS));
        assert_eq!(refreshes.try_recv(), Ok(()));
        assert_eq!(sender.take_refreshes(), REFRESH_HOTKEYS);
        assert!(matches!(
            messages.try_recv(),
            Ok(Message::Request(Request::Hide))
        ));
    }

    #[test]
    fn refresh_arriving_during_consumption_leaves_a_wake() {
        let (sender, refreshes) = RefreshState::channel();

        assert!(sender.refresh(REFRESH_TITLE));
        assert_eq!(refreshes.try_recv(), Ok(()));
        assert!(sender.refresh(REFRESH_MEDIA));
        assert_eq!(sender.take_refreshes(), REFRESH_TITLE | REFRESH_MEDIA);

        assert!(sender.refresh(REFRESH_HOTKEYS));
        assert_eq!(refreshes.try_recv(), Ok(()));
        assert_eq!(sender.take_refreshes(), REFRESH_HOTKEYS);
        assert_eq!(
            refreshes.try_recv(),
            Err(async_channel::TryRecvError::Empty)
        );
    }
}

struct Controller {
    sender: async_channel::Sender<Message>,
    #[cfg(windows)]
    refresh: Arc<RefreshState>,
    phase: Phase,
    focus: Option<FocusHandle>,
    _worker: Task<()>,
    #[cfg(windows)]
    media_generation: u64,
    #[cfg(windows)]
    connection: Option<ClientConnection>,
}

#[cfg(windows)]
struct ClientConnection {
    _updates: Task<()>,
    _preferences: Subscription,
    _hotkeys: Subscription,
}
impl Global for Controller {}

pub fn request(request: Request, cx: &mut App) {
    let Some(controller) = cx.try_global::<Controller>() else {
        if matches!(request, Request::Quit) {
            cx.quit();
        }
        return;
    };
    if controller.phase == Phase::Quitting {
        return;
    }
    if let Err(error) = controller.sender.try_send(Message::Request(request)) {
        log::error!("Cannot enqueue native window request: {error}");
        crate::feedback::show(
            crate::tm!("platform.this_window_action_is_temporarily_unavailable_try_again"),
            true,
            cx,
        );
    }
}

#[cfg(windows)]
pub fn connect(client: Arc<Client>, cx: &mut App) {
    let Some(controller) = cx.try_global::<Controller>() else {
        return;
    };
    if controller.phase == Phase::Quitting || controller.connection.is_some() {
        return;
    }
    let sender = controller.refresh.clone();
    let mut enabled = cx
        .global::<crate::preferences::Preferences>()
        .system_media_controls;
    let mut progress = cx
        .global::<crate::preferences::Preferences>()
        .taskbar_progress;
    let mut cover_preview = cx
        .global::<crate::preferences::Preferences>()
        .taskbar_cover_preview;
    let mut keep_screen_awake = cx
        .global::<crate::preferences::Preferences>()
        .keep_screen_awake;
    let mut locale = crate::i18n::Locale::current();
    let preference_sender = sender.clone();
    let preferences = cx.observe_global::<crate::preferences::Preferences>(move |cx| {
        let preferences = cx.global::<crate::preferences::Preferences>();
        let next = preferences.system_media_controls;
        let next_progress = preferences.taskbar_progress;
        let next_cover_preview = preferences.taskbar_cover_preview;
        let mut dirty = 0;
        if preferences.locale != locale {
            locale = preferences.locale;
            dirty |= REFRESH_MEDIA;
        }
        if next_progress != progress {
            progress = next_progress;
            dirty |= REFRESH_MEDIA;
        }
        if next_cover_preview != cover_preview {
            cover_preview = next_cover_preview;
            dirty |= REFRESH_MEDIA | REFRESH_PREVIEW;
        }
        if keep_screen_awake != preferences.keep_screen_awake {
            keep_screen_awake = preferences.keep_screen_awake;
            dirty |= REFRESH_MEDIA;
        }
        if next != enabled {
            enabled = next;
            let controller = cx.global_mut::<Controller>();
            controller.media_generation = controller.media_generation.wrapping_add(1);
            dirty |= REFRESH_MEDIA;
        }
        if dirty != 0 {
            preference_sender.refresh(dirty);
        }
    });
    let hotkeys = hotkeys::connect(sender.clone(), cx);
    let updates = client
        .updates
        .subscribe(crate::updates::PLAYBACK | crate::updates::ARTWORK | crate::updates::LIKES);
    let worker_sender = sender.clone();
    let worker = cx.spawn(async move |cx| {
        let mut previous_title = None;
        let mut previous_taskbar = None;
        let mut previous_preview = None;
        let mut media = smtc::RefreshGate::default();
        loop {
            let (media_enabled, taskbar_progress, preview_enabled) = cx.update(|cx| {
                let preferences = cx.global::<crate::preferences::Preferences>();
                (
                    preferences.system_media_controls,
                    preferences.taskbar_progress,
                    preferences.taskbar_cover_preview,
                )
            });
            {
                let snapshot = client.state.snapshot();
                let playback = &snapshot.playback;
                if previous_title.as_ref() != Some(&playback.title) {
                    if !worker_sender.refresh(REFRESH_TITLE) {
                        break;
                    }
                    previous_title = Some(playback.title.clone());
                }

                let artwork = &snapshot.artwork;
                let now = std::time::Instant::now();
                if media_enabled && media.due(playback, artwork.revision, now) {
                    if !worker_sender.refresh(REFRESH_MEDIA) {
                        break;
                    }
                    media.sent(playback, artwork.revision, now);
                }
                let taskbar = taskbar::Snapshot::new(
                    playback,
                    playback_liked(&client, playback),
                    taskbar_progress,
                );
                if previous_taskbar != Some(taskbar) {
                    if !worker_sender.refresh(REFRESH_MEDIA) {
                        break;
                    }
                    previous_taskbar = Some(taskbar);
                }
                let preview = preview_enabled
                    .then(|| taskbar_preview::Key::current(playback, artwork))
                    .flatten();
                if previous_preview.as_ref() != Some(&preview) {
                    if !worker_sender.refresh(REFRESH_PREVIEW) {
                        break;
                    }
                    previous_preview = Some(preview);
                }
            }
            if updates.recv().await.is_err() || worker_sender.wake.is_closed() {
                break;
            }
            if cx.update(|cx| cx.global::<Controller>().phase == Phase::Quitting) {
                break;
            }
        }
    });
    let connection = ClientConnection {
        _updates: worker,
        _preferences: preferences,
        _hotkeys: hotkeys,
    };
    cx.global_mut::<Controller>().connection = Some(connection);
}

#[cfg(not(windows))]
pub fn connect(_: Arc<Client>, _: &mut App) {}

#[cfg(windows)]
pub fn install(
    window: &Window,
    instance: Arc<instance::Instance>,
    initial_orpheus: Option<crate::orpheus_protocol::Intent>,
    cx: &mut App,
) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let handle = win32_window_handle(window).context("Cannot retrieve main window HWND")?;
    let hwnd = handle.hwnd.get();
    let main = window.window_handle();
    let (sender, messages) = async_channel::bounded(32);
    let (refresh, refreshes) = RefreshState::channel();
    window.on_window_should_close(cx, |_, cx| {
        let phase = cx.global::<Controller>().phase;
        if phase == Phase::Quitting {
            return true;
        }
        request(
            if phase == Phase::Ready {
                Request::Hide
            } else {
                Request::Quit
            },
            cx,
        );
        false
    });

    let owner_sender = sender.clone();
    let owner_refresh = refresh.clone();
    let worker = cx.spawn(async move |cx| {
        let host = native::NativeHost::install(hwnd, instance.wake_message(), owner_sender.clone())
            .and_then(|host| {
                instance.mark_ready(hwnd)?;
                Ok(host)
            });
        let host = match host {
            Ok(host) => host,
            Err(error) => {
                log::error!("Cannot install native integration: {error:#}");
                cx.update(|cx| cx.quit());
                return;
            }
        };
        cx.update(|cx| cx.global_mut::<Controller>().phase = Phase::Ready);
        NativeOwner {
            host,
            display_request: None,
            main,
            sender: owner_sender,
            refresh_state: owner_refresh,
            preview_key: None,
            preview_task: None,
            preview_requests: crate::latest_request::LatestRequest::default(),
        }
        .run(messages, refreshes, cx)
        .await;
    });

    cx.set_global(Controller {
        sender,
        refresh,
        phase: Phase::Starting,
        focus: None,
        _worker: worker,
        media_generation: 0,
        connection: None,
    });
    if let Some(intent) = initial_orpheus {
        request(Request::Show(Some(actions::Action::Orpheus(intent))), cx);
    }
    Ok(())
}

#[cfg(windows)]
struct NativeOwner {
    host: native::NativeHost,
    display_request: Option<display_request::DisplayRequest>,
    main: AnyWindowHandle,
    sender: async_channel::Sender<Message>,
    refresh_state: Arc<RefreshState>,
    preview_key: Option<taskbar_preview::Key>,
    preview_task: Option<Task<()>>,
    preview_requests: crate::latest_request::LatestRequest<(taskbar_preview::Key, Arc<[u8]>)>,
}

#[cfg(windows)]
impl NativeOwner {
    async fn run(
        mut self,
        messages: async_channel::Receiver<Message>,
        refreshes: async_channel::Receiver<()>,
        cx: &mut AsyncApp,
    ) {
        loop {
            tokio::select! {
                message = messages.recv() => {
                    let Ok(message) = message else { return };
                    if !self.handle(message, cx) {
                        drop(self);
                        cx.update(|cx| cx.quit());
                        return;
                    }
                }
                wake = refreshes.recv() => {
                    if wake.is_err() {
                        return;
                    }
                    self.refresh(self.refresh_state.take_refreshes(), cx);
                }
            }
        }
    }

    fn handle(&mut self, message: Message, cx: &mut AsyncApp) -> bool {
        match message {
            Message::Request(Request::Show(after)) => self.show(after, cx),
            Message::Request(Request::Hide) => self.hide(cx),
            Message::Request(Request::Quit) => {
                self.quit(cx);
                return false;
            }
            Message::Native(event) => self.handle_native(event, cx),
            Message::ProbeShortcut {
                generation,
                binding,
                reply,
            } => {
                let current = cx.update(|cx| cx.global::<hotkeys::State>().generation);
                let result = if current == generation {
                    self.host.probe_hotkey(&binding)
                } else {
                    Err(hotkeys::Failure::Unavailable)
                };
                let _ = reply.try_send(result);
            }
            Message::CoverDecoded {
                generation,
                key,
                pixels,
            } => {
                self.preview_task = None;
                if self.preview_requests.finish(generation) {
                    self.publish_preview(key, pixels, cx);
                }
                self.start_cover_preview(cx);
            }
        }
        true
    }

    fn refresh(&mut self, dirty: u8, cx: &mut AsyncApp) {
        if dirty & REFRESH_TITLE != 0 {
            let state = cx.update(tray_snapshot);
            if let Err(error) = self.host.update_title(&state.title) {
                log::error!("Cannot update tray title: {error:#}");
            }
        }
        if dirty & REFRESH_MEDIA != 0 {
            self.refresh_media(cx);
        }
        if dirty & REFRESH_PREVIEW != 0 {
            self.refresh_preview(cx);
        }
        if dirty & REFRESH_HOTKEYS != 0 {
            let config = cx.update(hotkeys::config);
            match self.host.sync_hotkeys(&config) {
                Ok(effective) => cx.update(|cx| hotkeys::publish(config.generation, effective, cx)),
                Err(error) => log::error!("Cannot synchronize global shortcuts: {error:#}"),
            }
        }
    }

    fn refresh_media(&mut self, cx: &mut AsyncApp) {
        let state = cx.update(|cx| {
            let owner = cx.try_global::<actions::Controller>()?;
            let snapshot = owner.client.state.snapshot();
            let playback = snapshot.playback.clone();
            let artwork = snapshot.artwork.clone();
            let preferences = cx.global::<crate::preferences::Preferences>();
            let taskbar = taskbar::Snapshot::new(
                &playback,
                playback_liked(&owner.client, &playback),
                preferences.taskbar_progress,
            );
            Some((
                taskbar,
                cx.global::<Controller>().media_generation,
                preferences.system_media_controls,
                preferences.keep_screen_awake && playback.playing,
                playback,
                artwork,
            ))
        });

        let Some((taskbar, generation, media_enabled, keep_awake, playback, artwork)) = state
        else {
            return;
        };

        if !keep_awake {
            self.display_request = None;
        } else if self.display_request.is_none() {
            match display_request::DisplayRequest::acquire() {
                Ok(request) => self.display_request = Some(request),
                Err(error) => log::warn!("Cannot keep the screen awake during playback: {error}"),
            }
        }
        if let Err(error) = self.host.sync_taskbar(taskbar) {
            log::error!("Cannot synchronize taskbar controls: {error:#}");
        }
        if let Err(error) = self
            .host
            .sync_media(generation, media_enabled, &playback, &artwork)
        {
            log::error!("Cannot synchronize system media controls: {error:#}");
        }
    }

    fn refresh_preview(&mut self, cx: &mut AsyncApp) {
        let preview = cx.update(|cx| {
            if !cx
                .global::<crate::preferences::Preferences>()
                .taskbar_cover_preview
            {
                return None;
            }
            let owner = cx.try_global::<actions::Controller>()?;
            let snapshot = owner.client.state.snapshot();
            let playback = &snapshot.playback;
            let artwork = &snapshot.artwork;
            Some((
                taskbar_preview::Key::current(playback, artwork)?,
                artwork.bytes.clone(),
            ))
        });
        self.refresh_cover_preview(preview, cx);
    }

    fn refresh_cover_preview(
        &mut self,
        preview: Option<(taskbar_preview::Key, Arc<[u8]>)>,
        cx: &mut AsyncApp,
    ) {
        let key = preview.as_ref().map(|(key, _)| key);
        if self.preview_key.as_ref() == key {
            return;
        }
        self.preview_key = key.cloned();
        if let Err(error) = self.host.set_cover_preview(None) {
            log::error!("Cannot clear previous taskbar cover preview: {error:#}");
        }
        match preview {
            Some(preview) => self.preview_requests.replace(preview),
            None => self.preview_requests.invalidate(),
        }
        self.start_cover_preview(cx);
    }

    fn start_cover_preview(&mut self, cx: &mut AsyncApp) {
        let Some((generation, (key, bytes))) = self.preview_requests.start() else {
            return;
        };
        // Keep the running task through synchronous decode completion. Dropping
        // its waiter cannot interrupt a decoder that is already executing.
        let sender = self.sender.clone();
        self.preview_task = Some(cx.spawn(async move |cx| {
            let pixels = cx
                .background_executor()
                .spawn(
                    async move { crate::image_decode::decode(&bytes, taskbar_preview::MAX_EDGE) },
                )
                .await;
            let message = Message::CoverDecoded {
                generation,
                key,
                pixels,
            };
            let _ = sender.send(message).await;
        }));
    }

    fn preview_is_current(&self, key: &taskbar_preview::Key, cx: &mut AsyncApp) -> bool {
        if self.preview_key.as_ref() != Some(key) {
            return false;
        }
        cx.update(|cx| {
            if !cx
                .global::<crate::preferences::Preferences>()
                .taskbar_cover_preview
            {
                return false;
            }
            let Some(owner) = cx.try_global::<actions::Controller>() else {
                return false;
            };
            let snapshot = owner.client.state.snapshot();
            let playback = &snapshot.playback;
            let artwork = &snapshot.artwork;
            taskbar_preview::Key::current(playback, artwork).as_ref() == Some(key)
        })
    }

    fn publish_preview(
        &mut self,
        key: taskbar_preview::Key,
        pixels: anyhow::Result<image::RgbaImage>,
        cx: &mut AsyncApp,
    ) {
        if !self.preview_is_current(&key, cx) {
            return;
        }
        let pixels = match pixels {
            Ok(pixels) => pixels,
            Err(error) => {
                log::warn!("Cannot decode taskbar cover preview: {error:#}");
                return;
            }
        };
        if let Err(error) = self.host.set_cover_preview(Some(pixels)) {
            log::error!("Cannot publish taskbar cover preview: {error:#}");
        }
    }

    fn handle_native(&mut self, event: native::Event, cx: &mut AsyncApp) {
        match event {
            native::Event::Show => self.show(None, cx),
            native::Event::Menu { x, y } => {
                let state = cx.update(tray_snapshot);
                cx.update(|cx| popup::open(state, x, y, cx));
            }
            native::Event::TaskbarCreated => {
                if !self.host.recreate_tray() && !cx.update(|cx| crate::visibility::is_shown(cx)) {
                    self.show(None, cx);
                }
            }
            native::Event::TaskbarButtonCreated => {
                self.host.reset_taskbar();
                self.refresh(REFRESH_MEDIA, cx);
            }
            native::Event::TaskbarClick(command) => {
                if let Some(action) = taskbar::click(command) {
                    cx.update(|cx| actions::dispatch(action, cx));
                }
            }
            native::Event::ThemeChanged => {
                if let Err(error) = self.host.sync_tray_theme() {
                    log::error!("Cannot update tray icon theme: {error:#}");
                }
                let taskbar = cx.update(|cx| {
                    let owner = cx.try_global::<actions::Controller>()?;
                    let snapshot = owner.client.state.snapshot();
                    let playback = &snapshot.playback;
                    Some(taskbar::Snapshot::new(
                        playback,
                        playback_liked(&owner.client, playback),
                        cx.global::<crate::preferences::Preferences>()
                            .taskbar_progress,
                    ))
                });
                if let Some(taskbar) = taskbar
                    && let Err(error) = self.host.sync_taskbar(taskbar)
                {
                    log::error!("Cannot update taskbar theme: {error:#}");
                }
            }
            native::Event::Media(event) => {
                cx.update(|cx| {
                    let enabled = cx
                        .global::<crate::preferences::Preferences>()
                        .system_media_controls;
                    let generation = cx.global::<Controller>().media_generation;
                    if let Some(action) = event.action(generation, enabled) {
                        actions::dispatch(action, cx);
                    }
                });
            }
            native::Event::Hotkey { generation, action } => {
                cx.update(|cx| {
                    let state = cx.global::<hotkeys::State>();
                    let preferences = cx.global::<crate::preferences::Preferences>();
                    if generation == state.generation
                        && !state.recording
                        && state.registered.contains_key(&action)
                        && preferences.global_enabled
                    {
                        actions::dispatch(actions::Action::Shortcut(action), cx);
                    }
                });
            }
        }
    }

    fn show(&mut self, after: Option<actions::Action>, cx: &mut AsyncApp) {
        if let Err(error) = self.host.show() {
            log::error!("Cannot show main window: {error:#}");
            return;
        }
        self.host.reset_taskbar();
        cx.update(|cx| {
            self.refresh_state.refresh(REFRESH_MEDIA);
            crate::visibility::set(true, cx);
            let focus = cx.global_mut::<Controller>().focus.take();
            let _ = self.main.update(cx, |_, window, cx| {
                if let Some(focus) = focus {
                    focus.focus(window, cx);
                }
            });
            cx.refresh_windows();
            if let Some(action) = after {
                actions::dispatch_view(action, cx);
            }
        });
    }

    fn hide(&mut self, cx: &mut AsyncApp) {
        if !cx.update(|cx| crate::visibility::is_shown(cx)) {
            return;
        }
        if !self.host.can_hide_to_tray() {
            cx.update(|cx| {
                let _ = self.main.update(cx, |_, window, cx| {
                    cx.stop_active_drag(window);
                    window.release_pointer();
                    window.minimize_window();
                });
            });
            return;
        }
        cx.update(|cx| {
            let focus = self
                .main
                .update(cx, |_, window, cx| {
                    crate::window_state::WindowState::capture(window, cx);
                    let focus = window.focused(cx);
                    cx.stop_active_drag(window);
                    window.release_pointer();
                    window.blur(cx);
                    focus
                })
                .ok()
                .flatten();
            cx.global_mut::<Controller>().focus = focus;
            crate::visibility::set(false, cx);
        });
        if let Err(error) = self.host.hide() {
            log::error!("Cannot hide main window: {error:#}");
            cx.update(|cx| {
                crate::visibility::set(true, cx);
                let focus = cx.global_mut::<Controller>().focus.take();
                let _ = self.main.update(cx, |_, window, cx| {
                    if let Some(focus) = focus {
                        focus.focus(window, cx);
                    }
                });
                cx.refresh_windows();
            });
        }
    }

    fn quit(&mut self, cx: &mut AsyncApp) {
        cx.update(|cx| {
            popup::close(cx);
            let controller = cx.global_mut::<Controller>();
            controller.phase = Phase::Quitting;
            controller.connection = None;
            crate::visibility::set(false, cx);
            if cx.try_global::<actions::Controller>().is_some() {
                crate::external_lyrics::release(cx);
            }
        });
        self.preview_task = None;
    }
}

#[cfg(windows)]
fn playback_liked(client: &Client, playback: &crate::service_adapter::state::Playback) -> bool {
    match crate::likes::playback_id(playback) {
        Some(crate::selection::TrackRef::Local(id)) => {
            client.likes.snapshot().members.contains(&id)
        }
        Some(crate::selection::TrackRef::Online(id)) => {
            client.online_likes.snapshot().members.contains(&id)
        }
        None => false,
    }
}

#[cfg(windows)]
fn tray_snapshot(cx: &mut App) -> tray::TrayState {
    let mut state = tray::TrayState {
        fm: false,
        heartbeat: false,
        title: String::new(),
        playing: false,
        liked: false,
        repeat: crate::service_adapter::state::RepeatMode::Off,
        shuffle: crate::service_adapter::state::ShuffleMode::Off,
        desktop_lyrics: cx
            .global::<crate::preferences::Preferences>()
            .desktop_lyric
            .enabled,
        dynamic_island: cx
            .global::<crate::preferences::Preferences>()
            .dynamic_island
            .enabled,
        taskbar_lyrics: cx
            .global::<crate::preferences::Preferences>()
            .taskbar_lyric
            .enabled,
    };
    if let Some(owner) = cx.try_global::<actions::Controller>() {
        let playback = owner.client.state.snapshot().playback.clone();
        state.title = playback.title.clone();
        state.playing = playback.playing;
        state.repeat = playback.repeat;
        state.shuffle = playback.shuffle;
        state.fm = playback.fm.is_some();
        state.heartbeat = playback.heartbeat;
        state.liked = playback_liked(&owner.client, &playback);
    }
    state
}

#[cfg(windows)]
fn dispatch_menu(action: tray::MenuAction, cx: &mut App) {
    use crate::shortcuts::Action as Shortcut;
    use actions::Action;
    use tray::MenuAction;
    let action = match action {
        MenuAction::Show => Action::ShowWindow,
        MenuAction::TogglePlay => Action::Shortcut(Shortcut::TogglePlay),
        MenuAction::Previous => Action::Shortcut(Shortcut::Previous),
        MenuAction::Next => Action::Shortcut(Shortcut::Next),
        MenuAction::SetRepeat(mode) => Action::SetRepeat(mode),
        MenuAction::SetShuffle(mode) => Action::SetShuffle(mode),
        MenuAction::ToggleLike => Action::ToggleLike,
        MenuAction::DesktopLyrics => Action::Shortcut(Shortcut::DesktopLyrics),
        MenuAction::DynamicIsland => Action::Shortcut(Shortcut::DynamicIsland),
        MenuAction::TaskbarLyrics => Action::Shortcut(Shortcut::TaskbarLyrics),
        MenuAction::Quit => Action::Quit,
    };
    actions::dispatch(action, cx);
}

#[cfg(not(windows))]
pub mod instance {
    pub struct Instance;
    impl Instance {
        pub fn acquire(_: &std::path::Path) -> anyhow::Result<Option<Self>> {
            Ok(Some(Self))
        }

        pub fn acquire_with_activation(
            _: &std::path::Path,
            _: Option<&crate::orpheus_protocol::ActivationRequest>,
        ) -> anyhow::Result<Option<Self>> {
            Ok(Some(Self))
        }
    }
}

#[cfg(not(windows))]
pub fn install(
    window: &Window,
    _: Arc<instance::Instance>,
    initial_orpheus: Option<crate::orpheus_protocol::Intent>,
    cx: &mut App,
) -> anyhow::Result<()> {
    let main = window.window_handle();
    let (sender, messages) = async_channel::bounded(32);
    let worker = cx.spawn(async move |cx| {
        while let Ok(message) = messages.recv().await {
            cx.update(|cx| match message {
                Message::Request(Request::Quit) => cx.quit(),
                Message::Request(Request::Hide) => {
                    let _ = main.update(cx, |_, window, _| window.minimize_window());
                }
                Message::Request(Request::Show(after)) => {
                    let _ = main.update(cx, |_, window, _| window.activate_window());
                    if let Some(action) = after {
                        actions::dispatch_view(action, cx);
                    }
                }
            });
        }
    });
    cx.set_global(Controller {
        sender,
        phase: Phase::Ready,
        focus: None,
        _worker: worker,
    });
    if let Some(intent) = initial_orpheus {
        request(Request::Show(Some(actions::Action::Orpheus(intent))), cx);
    }
    Ok(())
}
