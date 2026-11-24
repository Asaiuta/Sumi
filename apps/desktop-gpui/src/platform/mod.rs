//! One foreground owner for native integration. Win32 calls run outside GPUI borrows.
pub mod hotkeys;
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
mod native;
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

use crate::{actions, client::Client};
use gpui_kit::*;
use std::sync::Arc;

pub enum Request {
    Show(Option<actions::Action>),
    Hide,
    Quit,
    RefreshTitle,
    #[cfg(windows)]
    RefreshMedia,
    #[cfg(windows)]
    RefreshCoverPreview(taskbar_preview::Update),
    #[cfg(windows)]
    RefreshHotkeys,
    #[cfg(windows)]
    ProbeShortcut {
        generation: u64,
        binding: crate::shortcuts::Binding,
        reply: async_channel::Sender<Result<(), hotkeys::Failure>>,
    },
}

struct Controller {
    sender: async_channel::Sender<Request>,
    ready: bool,
    quitting: bool,
    focus: Option<FocusHandle>,
    _worker: Task<()>,
    updates: Option<Task<()>>,
    #[cfg(windows)]
    preferences: Option<Subscription>,
    #[cfg(windows)]
    media_wake: async_channel::Sender<()>,
    #[cfg(windows)]
    media_generation: u64,
    #[cfg(windows)]
    preview_wake: async_channel::Sender<()>,
    #[cfg(windows)]
    preview_updates: Option<async_channel::Receiver<()>>,
    #[cfg(windows)]
    preview_worker: Option<Task<()>>,
    #[cfg(windows)]
    hotkey_preferences: Option<Subscription>,
}
impl Global for Controller {}

pub fn request(request: Request, cx: &mut App) {
    let Some(controller) = cx.try_global::<Controller>() else {
        if matches!(request, Request::Quit) {
            cx.quit();
        }
        return;
    };
    if controller.quitting {
        return;
    }
    if let Err(error) = controller.sender.try_send(request) {
        log::error!("Cannot enqueue native window request: {error}");
        crate::feedback::show(
            crate::tm!("platform.this_window_action_is_temporarily_unavailable_try_again"),
            true,
            cx,
        );
    }
}

pub fn connect(client: Arc<Client>, cx: &mut App) {
    let Some(controller) = cx.try_global::<Controller>() else {
        return;
    };
    let sender = controller.sender.clone();
    let updates = client
        .updates
        .subscribe(crate::updates::PLAYBACK | crate::updates::ARTWORK | crate::updates::LIKES);
    #[cfg(windows)]
    let preview_client = client.clone();
    #[cfg(windows)]
    let media_wake = controller.media_wake.clone();
    #[cfg(windows)]
    let preview_wake = controller.preview_wake.clone();
    #[cfg(windows)]
    let preview_updates = cx.global_mut::<Controller>().preview_updates.take();
    #[cfg(windows)]
    let preview_sender = sender.clone();
    #[cfg(windows)]
    {
        let preference_wake = media_wake.clone();
        let cover_preview_wake = preview_wake.clone();
        let mut enabled = cx
            .global::<crate::preferences::Preferences>()
            .system_media_controls;
        let mut progress = cx
            .global::<crate::preferences::Preferences>()
            .taskbar_progress;
        let mut cover_preview = cx
            .global::<crate::preferences::Preferences>()
            .taskbar_cover_preview;
        let mut locale = crate::i18n::Locale::current();
        let preferences = cx.observe_global::<crate::preferences::Preferences>(move |cx| {
            let preferences = cx.global::<crate::preferences::Preferences>();
            let next = preferences.system_media_controls;
            let next_progress = preferences.taskbar_progress;
            let next_cover_preview = preferences.taskbar_cover_preview;
            if preferences.locale != locale {
                locale = preferences.locale;
                let _ = preference_wake.try_send(());
            }
            if next_progress != progress {
                progress = next_progress;
                let _ = preference_wake.try_send(());
            }
            if next_cover_preview != cover_preview {
                cover_preview = next_cover_preview;
                let _ = preference_wake.try_send(());
                let _ = cover_preview_wake.try_send(());
            }
            if next != enabled {
                enabled = next;
                // Invalidate queued callbacks synchronously, including off/on
                // edits coalesced before the native owner can consume its wake.
                let controller = cx.global_mut::<Controller>();
                controller.media_generation = controller.media_generation.wrapping_add(1);
                // Capacity one coalesces edits; the owner samples latest preferences.
                let _ = preference_wake.try_send(());
            }
        });
        cx.global_mut::<Controller>().preferences = Some(preferences);
    }
    let worker = cx.spawn(async move |cx| {
        let mut previous = None;
        #[cfg(windows)]
        let mut media = smtc::RefreshGate::default();
        #[cfg(windows)]
        let mut previous_taskbar = None;
        loop {
            #[cfg(windows)]
            let (media_enabled, taskbar_progress) = cx.update(|cx| {
                let preferences = cx.global::<crate::preferences::Preferences>();
                (
                    preferences.system_media_controls,
                    preferences.taskbar_progress,
                )
            });
            {
                let playback = client.playback.lock().expect("playback state poisoned");
                if previous.as_ref() != Some(&playback.title)
                    && sender.try_send(Request::RefreshTitle).is_ok()
                {
                    previous = Some(playback.title.clone());
                }
                #[cfg(windows)]
                {
                    let artwork = client
                        .artwork
                        .lock()
                        .expect("artwork state poisoned")
                        .revision;
                    let now = std::time::Instant::now();
                    if media_enabled && media.due(&playback, artwork, now) {
                        let _ = media_wake.try_send(());
                        media.sent(&playback, artwork, now);
                    }
                    let taskbar = taskbar::Snapshot::new(
                        &playback,
                        playback_liked(&client, &playback),
                        taskbar_progress,
                    );
                    if previous_taskbar != Some(taskbar) {
                        let _ = media_wake.try_send(());
                        previous_taskbar = Some(taskbar);
                    }
                }
            }
            if updates.recv().await.is_err() || sender.is_closed() {
                break;
            }
            if cx.update(|cx| cx.global::<Controller>().quitting) {
                break;
            }
        }
    });
    cx.global_mut::<Controller>().updates = Some(worker);

    #[cfg(windows)]
    if let Some(preview_updates) = preview_updates {
        let worker = cx.spawn(async move |cx| {
            let mut previous: Option<Option<taskbar_preview::Key>> = None;
            let updates = preview_client
                .updates
                .subscribe(crate::updates::PLAYBACK | crate::updates::ARTWORK);
            loop {
                let (enabled, playback, artwork) = cx.update(|cx| {
                    let enabled = cx
                        .global::<crate::preferences::Preferences>()
                        .taskbar_cover_preview;
                    let playback = preview_client
                        .playback
                        .lock()
                        .expect("playback state poisoned")
                        .clone();
                    let artwork = preview_client
                        .artwork
                        .lock()
                        .expect("artwork state poisoned")
                        .clone();
                    (enabled, playback, artwork)
                });
                let key = enabled
                    .then(|| taskbar_preview::Key::current(&playback, &artwork))
                    .flatten();
                if previous.as_ref() != Some(&key) {
                    previous = Some(key.clone());
                    if let Some(key) = key {
                        let bytes = artwork.bytes.clone();
                        let decoded =
                            cx.background_executor()
                                .spawn(async move {
                                    crate::image_decode::decode(&bytes, 640).map(Arc::new)
                                })
                                .await;
                        let current = cx.update(|cx| {
                            if !cx
                                .global::<crate::preferences::Preferences>()
                                .taskbar_cover_preview
                            {
                                return false;
                            }
                            let playback = preview_client
                                .playback
                                .lock()
                                .expect("playback state poisoned");
                            let artwork = preview_client
                                .artwork
                                .lock()
                                .expect("artwork state poisoned");
                            taskbar_preview::Key::current(&playback, &artwork).as_ref()
                                == Some(&key)
                        });
                        if current {
                            let pixels = match decoded {
                                Ok(pixels) => Some(pixels),
                                Err(error) => {
                                    log::warn!("Cannot decode taskbar cover preview: {error:#}");
                                    None
                                }
                            };
                            if preview_sender
                                .send(Request::RefreshCoverPreview(taskbar_preview::Update {
                                    key: Some(key),
                                    pixels,
                                }))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    } else if preview_sender
                        .send(Request::RefreshCoverPreview(taskbar_preview::Update {
                            key: None,
                            pixels: None,
                        }))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                enum Wake {
                    Preference(Result<(), async_channel::RecvError>),
                    Update(Result<(), async_channel::RecvError>),
                }
                let wake = futures_lite::future::race(
                    async { Wake::Preference(preview_updates.recv().await) },
                    async { Wake::Update(updates.recv().await) },
                )
                .await;
                if matches!(wake, Wake::Preference(Err(_)) | Wake::Update(Err(_))) {
                    break;
                }
            }
        });
        cx.global_mut::<Controller>().preview_worker = Some(worker);
    }
}

#[cfg(windows)]
pub fn install(
    window: &Window,
    instance: Arc<instance::Instance>,
    cx: &mut App,
) -> anyhow::Result<()> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)
        .map_err(|error| anyhow::anyhow!("Cannot borrow main window handle: {error}"))?
        .as_raw()
    else {
        anyhow::bail!("The main window has no Win32 handle");
    };
    let hwnd = handle.hwnd.get();
    let main = window.window_handle();
    let (sender, requests) = async_channel::bounded(32);
    let (media_wake, media_updates) = async_channel::bounded(1);
    let (preview_wake, preview_updates) = async_channel::bounded(1);
    let (hotkey_wake, hotkey_updates) = async_channel::bounded(1);
    let (events_sender, events) = async_channel::bounded(32);
    window.on_window_should_close(cx, |_, cx| {
        let controller = cx.global::<Controller>();
        if controller.quitting {
            return true;
        }
        let next = if controller.ready {
            Request::Hide
        } else {
            Request::Quit
        };
        request(next, cx);
        false
    });
    let worker = cx.spawn(async move |cx| {
        let host = native::NativeHost::install(hwnd, instance.wake_message(), events_sender);
        let mut host = match host.and_then(|host| {
            instance.mark_ready(hwnd)?;
            Ok(host)
        }) {
            Ok(host) => host,
            Err(error) => {
                log::error!("Cannot install native integration: {error:#}");
                cx.update(|cx| cx.quit());
                return;
            }
        };
        cx.update(|cx| cx.global_mut::<Controller>().ready = true);
        enum Input {
            Request(Result<Request, async_channel::RecvError>),
            Native(Result<native::Event, async_channel::RecvError>),
            Media(Result<(), async_channel::RecvError>),
            Hotkeys(Result<(), async_channel::RecvError>),
        }
        loop {
            let input = futures_lite::future::race(
                async { Input::Request(requests.recv().await) },
                futures_lite::future::race(
                    async { Input::Native(events.recv().await) },
                    futures_lite::future::race(
                        async { Input::Media(media_updates.recv().await) },
                        async { Input::Hotkeys(hotkey_updates.recv().await) },
                    ),
                ),
            )
            .await;
            let request = match input {
                Input::Request(Ok(request)) => request,
                Input::Media(Ok(())) => Request::RefreshMedia,
                Input::Hotkeys(Ok(())) => Request::RefreshHotkeys,
                Input::Native(Ok(native::Event::Hotkey {
                    generation,
                    action,
                    combination,
                })) => {
                    if host.accepts_hotkey(generation, action, combination) {
                        cx.update(|cx| {
                            let state = cx.global::<hotkeys::State>();
                            let preferences = cx.global::<crate::preferences::Preferences>();
                            if generation == state.generation
                                && !state.recording
                                && preferences.global_enabled
                            {
                                actions::dispatch(actions::Action::Shortcut(action), cx);
                            }
                        });
                    }
                    continue;
                }
                Input::Native(Ok(native::Event::Show)) => Request::Show(None),
                Input::Native(Ok(native::Event::TaskbarCreated)) => {
                    if let Err(error) = host.recreate_tray() {
                        log::error!("Cannot recreate tray icon: {error:#}");
                    }
                    continue;
                }
                Input::Native(Ok(native::Event::TaskbarButtonCreated)) => {
                    host.reset_taskbar();
                    Request::RefreshMedia
                }
                Input::Native(Ok(native::Event::ThemeChanged)) => {
                    if let Err(error) = host.sync_tray_theme() {
                        log::error!("Cannot update tray icon theme: {error:#}");
                    }
                    Request::RefreshMedia
                }
                Input::Native(Ok(native::Event::TaskbarClick(command))) => {
                    if let Some(action) = taskbar::click(command) {
                        cx.update(|cx| actions::dispatch(action, cx));
                    }
                    continue;
                }
                Input::Native(Ok(native::Event::Menu { x, y })) => {
                    let state = cx.update(tray_snapshot);
                    cx.update(|cx| popup::open(state, x, y, cx));
                    continue;
                }
                Input::Native(Ok(native::Event::Media(event))) => {
                    cx.update(|cx| {
                        let enabled = cx
                            .global::<crate::preferences::Preferences>()
                            .system_media_controls;
                        let generation = cx.global::<Controller>().media_generation;
                        if let Some(action) = event.action(generation, enabled) {
                            actions::dispatch(action, cx);
                        }
                    });
                    continue;
                }
                Input::Request(Err(_))
                | Input::Native(Err(_))
                | Input::Media(Err(_))
                | Input::Hotkeys(Err(_)) => break,
            };
            match request {
                Request::Show(after) => {
                    if let Err(error) = host.show() {
                        log::error!("Cannot show main window: {error:#}");
                        continue;
                    }
                    host.reset_taskbar();
                    cx.update(|cx| {
                        let _ = cx.global::<Controller>().media_wake.try_send(());
                        crate::visibility::set(true, cx);
                        let focus = cx.global_mut::<Controller>().focus.take();
                        let _ = main.update(cx, |_, window, cx| {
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
                Request::Hide => {
                    if !cx.update(|cx| crate::visibility::is_shown(cx)) {
                        continue;
                    }
                    cx.update(|cx| {
                        let focus = main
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
                    if let Err(error) = host.hide() {
                        log::error!("Cannot hide main window: {error:#}");
                        cx.update(|cx| {
                            crate::visibility::set(true, cx);
                            let focus = cx.global_mut::<Controller>().focus.take();
                            let _ = main.update(cx, |_, window, cx| {
                                if let Some(focus) = focus {
                                    focus.focus(window, cx);
                                }
                            });
                            cx.refresh_windows();
                        });
                    }
                }
                Request::RefreshTitle => {
                    let state = cx.update(tray_snapshot);
                    if let Err(error) = host.update_title(&state.title) {
                        log::error!("Cannot update tray title: {error:#}");
                    }
                }
                Request::RefreshHotkeys => {
                    let config = cx.update(hotkeys::config);
                    match host.sync_hotkeys(&config) {
                        Ok(effective) => {
                            cx.update(|cx| hotkeys::publish(config.generation, effective, cx))
                        }
                        Err(error) => log::error!("Cannot synchronize global shortcuts: {error:#}"),
                    }
                }
                Request::ProbeShortcut {
                    generation,
                    binding,
                    reply,
                } => {
                    let current = cx.update(|cx| cx.global::<hotkeys::State>().generation);
                    let result = if current == generation {
                        host.probe_hotkey(&binding)
                    } else {
                        Err(hotkeys::Failure::Unavailable)
                    };
                    let _ = reply.try_send(result);
                }
                Request::RefreshCoverPreview(update) => {
                    let current = cx.update(|cx| {
                        let preferences = cx.global::<crate::preferences::Preferences>();
                        let owner = cx.try_global::<actions::Controller>()?;
                        let playback = owner
                            .client
                            .playback
                            .lock()
                            .expect("playback state poisoned");
                        let artwork = owner.client.artwork.lock().expect("artwork state poisoned");
                        Some(
                            preferences
                                .taskbar_cover_preview
                                .then(|| taskbar_preview::Key::current(&playback, &artwork))
                                .flatten(),
                        )
                    });
                    if current.as_ref().and_then(|current| current.as_ref()) != update.key.as_ref()
                    {
                        continue;
                    }
                    if let Some(key) = update.key.as_ref() {
                        if update.pixels.is_some() {
                            if let Err(error) = host.sync_cover_preview(true, Some(key.clone())) {
                                log::error!("Cannot enable taskbar cover preview: {error:#}");
                                continue;
                            }
                            if let Err(error) = host.set_cover_preview(update) {
                                log::error!("Cannot publish taskbar cover preview: {error:#}");
                            }
                        } else if let Err(error) = host.sync_cover_preview(false, None) {
                            log::error!("Cannot clear failed taskbar cover preview: {error:#}");
                        }
                    } else {
                        let enabled = cx.update(|cx| {
                            cx.global::<crate::preferences::Preferences>()
                                .taskbar_cover_preview
                        });
                        if let Err(error) = host.sync_cover_preview(enabled, None) {
                            log::error!("Cannot clear taskbar cover preview: {error:#}");
                        }
                    }
                }
                Request::RefreshMedia => {
                    let state = cx.update(|cx| {
                        let owner = cx.try_global::<actions::Controller>()?;
                        let playback = owner
                            .client
                            .playback
                            .lock()
                            .expect("playback state poisoned")
                            .clone();
                        let artwork = owner
                            .client
                            .artwork
                            .lock()
                            .expect("artwork state poisoned")
                            .clone();
                        let taskbar = taskbar::Snapshot::new(
                            &playback,
                            playback_liked(&owner.client, &playback),
                            cx.global::<crate::preferences::Preferences>()
                                .taskbar_progress,
                        );
                        Some((
                            taskbar,
                            cx.global::<Controller>().media_generation,
                            cx.global::<crate::preferences::Preferences>()
                                .system_media_controls,
                            cx.global::<crate::preferences::Preferences>()
                                .taskbar_cover_preview,
                            playback,
                            artwork,
                        ))
                    });
                    if let Some((taskbar, generation, enabled, cover_preview, playback, artwork)) =
                        state
                    {
                        if let Err(error) = host.sync_taskbar(taskbar) {
                            log::error!("Cannot synchronize taskbar controls: {error:#}");
                        }
                        let key = cover_preview
                            .then(|| taskbar_preview::Key::current(&playback, &artwork))
                            .flatten();
                        if let Err(error) = host.sync_cover_preview(cover_preview, key) {
                            log::error!("Cannot synchronize taskbar cover preview: {error:#}");
                        }
                        if let Err(error) =
                            host.sync_media(generation, enabled, &playback, &artwork)
                        {
                            log::error!("Cannot synchronize system media controls: {error:#}");
                        }
                    }
                }
                Request::Quit => {
                    cx.update(|cx| {
                        popup::close(cx);
                        let controller = cx.global_mut::<Controller>();
                        controller.quitting = true;
                        controller.updates = None;
                        controller.preview_worker = None;
                        controller.preview_updates = None;
                        controller.preferences = None;
                        controller.hotkey_preferences = None;
                        crate::visibility::set(false, cx);
                        if cx.try_global::<actions::Controller>().is_some() {
                            crate::desktop_lyrics::release(cx);
                        }
                    });
                    drop(host);
                    cx.update(|cx| cx.quit());
                    return;
                }
            }
        }
    });
    cx.set_global(Controller {
        sender,
        ready: false,
        quitting: false,
        focus: None,
        _worker: worker,
        updates: None,
        preferences: None,
        media_wake,
        media_generation: 0,
        preview_wake,
        preview_updates: Some(preview_updates),
        preview_worker: None,
        hotkey_preferences: None,
    });
    let subscription = hotkeys::connect(hotkey_wake, cx);
    cx.global_mut::<Controller>().hotkey_preferences = Some(subscription);
    Ok(())
}

#[cfg(windows)]
fn playback_liked(client: &Client, playback: &crate::model::Playback) -> bool {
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
        repeat: crate::model::RepeatMode::Off,
        shuffle: crate::model::ShuffleMode::Off,
        desktop_lyrics: cx
            .global::<crate::preferences::Preferences>()
            .desktop_lyric
            .enabled,
    };
    if let Some(owner) = cx.try_global::<actions::Controller>() {
        let playback = owner
            .client
            .playback
            .lock()
            .expect("playback state poisoned")
            .clone();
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
    }
}

#[cfg(not(windows))]
pub fn install(window: &Window, _: Arc<instance::Instance>, cx: &mut App) -> anyhow::Result<()> {
    let main = window.window_handle();
    let (sender, receiver) = async_channel::bounded(32);
    let worker = cx.spawn(async move |cx| {
        while let Ok(request) = receiver.recv().await {
            cx.update(|cx| match request {
                Request::Quit => cx.quit(),
                Request::Hide => {
                    let _ = main.update(cx, |_, window, _| window.minimize_window());
                }
                Request::Show(after) => {
                    let _ = main.update(cx, |_, window, _| window.activate_window());
                    if let Some(action) = after {
                        actions::dispatch_view(action, cx);
                    }
                }
                Request::RefreshTitle => {}
            });
        }
    });
    cx.set_global(Controller {
        sender,
        ready: true,
        quitting: false,
        focus: None,
        _worker: worker,
        updates: None,
    });
    Ok(())
}
