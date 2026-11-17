//! One foreground owner for native integration. Win32 calls run outside GPUI borrows.
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod popup;
#[cfg(windows)]
mod smtc;
#[cfg(windows)]
mod tray;

use crate::{actions, client::Client};
use gpui_kit::*;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum Request {
    Show(Option<actions::Action>),
    Hide,
    Quit,
    RefreshTitle,
    #[cfg(windows)]
    RefreshMedia,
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
        crate::feedback::show("窗口操作暂时无法执行，请重试", true, cx);
    }
}

pub fn connect(client: Arc<Client>, cx: &mut App) {
    let Some(controller) = cx.try_global::<Controller>() else {
        return;
    };
    let sender = controller.sender.clone();
    let updates = client
        .updates
        .subscribe(crate::updates::PLAYBACK | crate::updates::ARTWORK);
    #[cfg(windows)]
    let media_wake = controller.media_wake.clone();
    #[cfg(windows)]
    {
        let preference_wake = media_wake.clone();
        let mut enabled = cx
            .global::<crate::preferences::Preferences>()
            .system_media_controls;
        let preferences = cx.observe_global::<crate::preferences::Preferences>(move |cx| {
            let next = cx
                .global::<crate::preferences::Preferences>()
                .system_media_controls;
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
        loop {
            #[cfg(windows)]
            let media_enabled = cx.update(|cx| {
                cx.global::<crate::preferences::Preferences>()
                    .system_media_controls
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
        }
        loop {
            let input = futures_lite::future::race(
                async { Input::Request(requests.recv().await) },
                futures_lite::future::race(async { Input::Native(events.recv().await) }, async {
                    Input::Media(media_updates.recv().await)
                }),
            )
            .await;
            let request = match input {
                Input::Request(Ok(request)) => request,
                Input::Media(Ok(())) => Request::RefreshMedia,
                Input::Native(Ok(native::Event::Show)) => Request::Show(None),
                Input::Native(Ok(native::Event::TaskbarCreated)) => {
                    if let Err(error) = host.recreate_tray() {
                        log::error!("Cannot recreate tray icon: {error:#}");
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
                Input::Request(Err(_)) | Input::Native(Err(_)) | Input::Media(Err(_)) => break,
            };
            match request {
                Request::Show(after) => {
                    if let Err(error) = host.show() {
                        log::error!("Cannot show main window: {error:#}");
                        continue;
                    }
                    cx.update(|cx| {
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
                        Some((
                            cx.global::<Controller>().media_generation,
                            cx.global::<crate::preferences::Preferences>()
                                .system_media_controls,
                            playback,
                            artwork,
                        ))
                    });
                    if let Some((generation, enabled, playback, artwork)) = state
                        && let Err(error) =
                            host.sync_media(generation, enabled, &playback, &artwork)
                    {
                        log::error!("Cannot synchronize system media controls: {error:#}");
                    }
                }
                Request::Quit => {
                    cx.update(|cx| {
                        popup::close(cx);
                        let controller = cx.global_mut::<Controller>();
                        controller.quitting = true;
                        controller.updates = None;
                        controller.preferences = None;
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
    });
    Ok(())
}

#[cfg(windows)]
fn tray_snapshot(cx: &mut App) -> tray::TrayState {
    let mut state = tray::TrayState {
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
        state.liked = match crate::likes::playback_id(&playback) {
            Some(crate::selection::TrackRef::Local(id)) => {
                owner.client.likes.snapshot().members.contains(&id)
            }
            Some(crate::selection::TrackRef::Online(id)) => {
                owner.client.online_likes.snapshot().members.contains(&id)
            }
            None => false,
        };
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
