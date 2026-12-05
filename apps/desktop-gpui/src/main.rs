#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use crate::theme::tokens;

rust_i18n::i18n!("locales", fallback = "en-US");
mod i18n;

mod account;
mod actions;
mod assets;
mod background;
mod batch_toolbar;
mod close;
mod cloud;
mod collections;
mod confirmation;
mod controls;
mod cover_cache;
mod cover_card;
mod cover_image;
mod daily;
mod desktop_lyrics;
mod detail_header;
mod downloads;
mod favorites;
mod feedback;
mod file_clipboard;
mod filter_input;
mod folders;
mod formatting;
mod home;
mod image_decode;
#[cfg(test)]
mod integration;
mod json_store;
mod latest_request;
mod library;
mod liked;
mod likes;
mod list_actions;
mod list_drag;
mod local_actions;
mod local_catalog;
mod local_track;
mod lyric_clock;
mod lyric_content;
mod lyric_timing;
mod mcp;
mod media_sources;
mod menu;
mod metadata_editor;
mod modal;
#[cfg(all(windows, feature = "native-probe"))]
mod native_probe;
mod navigation;
mod ncm;
mod online;
mod online_likes;
mod online_playback;
mod online_track;
mod paged_list;
mod paint_scale;
mod palette;
mod platform;
mod player;
mod playlist_picker;
mod playlists;
mod popup;
mod preferences;
mod progress;
mod queue;
mod recent;
mod recognition;
mod recommendations;
mod render_probe;
mod runtime;
mod search;
mod select_field;
mod selection;
mod service_adapter;
mod service_config;
mod settings;
mod shared_cover;
mod shell;
mod shortcuts;
mod sidebar_config;
mod sidebar_preferences;
mod statistics;
mod surface;
mod text_input;
mod theme;
mod tooltip;
mod track_filter;
mod track_menu;
mod track_row;
mod track_sort;
mod typography;
mod updates;
mod value_slider;
mod visibility;
mod window_chrome;
mod window_state;
mod workers;

use gpui_kit::{prelude::FluentBuilder, *};
use std::sync::Arc;

mod performance_monitor;

struct Desktop {
    covers: Arc<cover_cache::CoverCache>,
    shell: Entity<shell::Shell>,
    recognition: Entity<recognition::RecognitionDialog>,
    sidebar_config: Entity<sidebar_config::Config>,
    header: Entity<shell::WindowHeader>,
    player: Entity<player::PlayerView>,
    settings: Entity<settings::SettingsView>,
    close: Entity<close::CloseDialog>,
    _player_navigation: Subscription,
    _visibility: Vec<Subscription>,
    _appearance: Subscription,
    _preferences: Subscription,
    _lyric_library: Subscription,
    _lyric_exclusion: Subscription,
    _covers: Task<()>,
    focus: FocusHandle,
    _bounds: Subscription,
    _placement_errors: Task<()>,
    performance: performance_monitor::Monitor,
    performance_task: Option<Task<()>>,
    _performance_preference: Subscription,
}
impl Desktop {
    fn new(
        client: Arc<service_adapter::Client>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        feedback::connect(client.feedback.clone(), window, cx);
        client.configure_lyrics(&cx.global::<preferences::Preferences>().local_lyrics);
        client.configure_lyric_exclusion(&cx.global::<preferences::Preferences>().lyric_exclusion);
        let exclusion_client = client.clone();
        let lyric_exclusion =
            preferences::observe(preferences::Scope::LyricExclusion, cx, move |_, cx| {
                exclusion_client.configure_lyric_exclusion(
                    &cx.global::<preferences::Preferences>().lyric_exclusion,
                );
            });
        let lyric_client = client.clone();
        let lyric_library =
            preferences::observe(preferences::Scope::LyricLibrary, cx, move |_, cx| {
                lyric_client
                    .configure_lyrics(&cx.global::<preferences::Preferences>().local_lyrics);
            });
        let sources = cx.new(|_| media_sources::Sources::new(client.clone()));
        let settings =
            cx.new(|cx| settings::SettingsView::new(client.clone(), sources.clone(), window, cx));
        let sidebar_config = cx.new(|cx| sidebar_config::Config::new(client.clone(), cx));
        let shell = cx.new(|cx| {
            shell::Shell::new(
                client.clone(),
                settings.clone(),
                sources,
                sidebar_config.clone(),
                window,
                cx,
            )
        });
        let recognition = shell.read(cx).recognition_dialog();
        let header = cx.new(|cx| shell::WindowHeader::new(&shell, cx));
        let player =
            cx.new(|cx| player::PlayerView::new(client.clone(), settings.clone(), window, cx));
        let shell_navigation = shell.downgrade();
        let player_navigation = cx.subscribe_in(
            &player,
            window,
            move |_, _, event: &navigation::Navigate, window, cx| {
                let _ = shell_navigation.update(cx, |shell, cx| {
                    shell.navigate(event.0.clone(), window, cx);
                });
            },
        );
        let close = cx.new(close::CloseDialog::new);
        let mut monitor_enabled = cx
            .global::<preferences::Preferences>()
            .show_performance_monitor;
        let performance_preference = cx.observe_global::<preferences::Preferences>(move |_, cx| {
            let enabled = cx
                .global::<preferences::Preferences>()
                .show_performance_monitor;
            if enabled != monitor_enabled {
                monitor_enabled = enabled;
                cx.notify();
            }
        });
        actions::init(
            client.clone(),
            window.window_handle(),
            shell.downgrade(),
            player.downgrade(),
            settings.downgrade(),
            close.downgrade(),
            cx,
        );
        desktop_lyrics::init(cx);
        platform::connect(client.clone(), cx);
        let preferences = cx.global::<preferences::Preferences>();
        if preferences.auto_play_on_startup || preferences.remember_playback_progress {
            let request = client.services.playback().restore_at_startup(
                preferences.auto_play_on_startup,
                preferences.remember_playback_progress,
            );
            cx.spawn(async move |_, _| {
                let result = match request {
                    Ok(ticket) => ticket.result().await,
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    log::warn!("Could not restore playback on startup: {error}");
                }
            })
            .detach();
        }
        let appearance = cx.observe_window_appearance(window, |_, _, cx| {
            if cx.global::<preferences::Preferences>().color_mode == preferences::ColorMode::System
            {
                theme::apply(preferences::ColorMode::System, cx);
                cx.refresh_windows();
            }
        });
        let updates = client.updates.subscribe(updates::COVERS);
        let covers = crate::updates::observe(updates, cx, |_, cx| cx.notify());
        let errors = cx.global::<window_state::WindowState>().errors();
        let placement_errors = cx.spawn(async move |this, cx| {
            while let Ok(message) = errors.recv().await {
                if this
                    .update(cx, |_, cx| feedback::show(message, true, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            covers: client.covers.clone(),
            shell,
            recognition,
            sidebar_config,
            header,
            player,
            settings,
            close,
            _player_navigation: player_navigation,
            _lyric_library: lyric_library,
            _lyric_exclusion: lyric_exclusion,
            _visibility: visibility::observe(window, cx, |_, _, cx| cx.notify()),
            _appearance: appearance,
            _preferences: preferences::observe(preferences::Scope::DesktopLyrics, cx, |_, cx| {
                desktop_lyrics::sync(cx);
                cx.notify();
            }),
            _covers: covers,
            focus: cx.focus_handle(),
            _bounds: cx.observe_window_bounds(window, |_, window, cx| {
                window_state::WindowState::capture(window, cx)
            }),
            _placement_errors: placement_errors,
            performance: performance_monitor::Monitor::default(),
            performance_task: None,
            _performance_preference: performance_preference,
        }
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::DESKTOP);
        // This uncached window owner runs for every route, including account
        // popups and lists whose content may be replayed from sibling caches.
        self.covers.release_retired(window);
        let visible = visibility::is_visible(window, cx);
        let monitor = visible
            && cx
                .global::<preferences::Preferences>()
                .show_performance_monitor;
        if monitor {
            self.performance.record_frame();
            if self.performance_task.is_none() {
                let executor = cx.background_executor().clone();
                self.performance_task = Some(cx.spawn(async move |this, cx| {
                    let mut start = std::time::Instant::now();
                    loop {
                        let (end, memory) = performance_monitor::sample_process(&executor).await;
                        if this
                            .update(cx, |desktop, cx| {
                                desktop
                                    .performance
                                    .sample(end.duration_since(start), memory);
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                        start = end;
                    }
                }));
            }
        } else if self.performance_task.take().is_some() {
            self.performance.reset();
        }
        if !visible {
            return div().size_full().into_any_element();
        }
        let covered = self.player.read(cx).covers_shell();
        div()
            .id("desktop-shortcuts")
            .track_focus(&self.focus)
            .key_context("Desktop")
            // Claim application shortcuts before a focused control can arm its
            // Enter/Space click. Text and modal contexts keep their own input.
            .capture_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if window.context_stack().iter().any(|context| {
                    context.primary().is_some_and(|entry| {
                        matches!(
                            entry.key.as_ref(),
                            "Input"
                                | "TextInput"
                                | "Dialog"
                                | "Select"
                                | "Menu"
                                | "Popover"
                                | "PopoverContent"
                        )
                    })
                }) {
                    return;
                }
                if let Some(action) = cx
                    .global::<preferences::Preferences>()
                    .shortcuts
                    .matching(&event.keystroke)
                {
                    window.prevent_default();
                    if crate::platform::hotkeys::owns_key(action, &event.keystroke, cx)
                        || (event.is_held && !action.repeats())
                    {
                        cx.stop_propagation();
                        return;
                    }
                    cx.defer(move |cx| actions::dispatch(actions::Action::Shortcut(action), cx));
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .font(theme::app_font(cx))
            .text_size(px(14.))
            .line_height(relative(1.5))
            .text_color(rgb(crate::theme::colors(cx).ink))
            .bg(rgb(crate::theme::colors(cx).page))
            .when(!covered, |view| {
                view.child(
                    self.header.clone().cached(
                        StyleRefinement::default()
                            .w_full()
                            .h(px(64.))
                            .flex_shrink_0(),
                    ),
                )
                .child(self.shell.clone())
            })
            .when(covered, |view| view.child(div().flex_1().min_h_0()))
            .child(self.player.clone())
            .child(self.recognition.clone())
            .child(
                self.settings
                    .clone()
                    .cached(StyleRefinement::default().absolute().size_full()),
            )
            .child(self.sidebar_config.clone())
            .child(cx.global::<feedback::Feedback>().0.clone())
            .child(self.close.clone())
            .when(monitor, |view| view.child(self.performance.element(cx)))
            .into_any_element()
    }
}
struct Startup {
    desktop: Option<Entity<Desktop>>,
    error: Option<crate::i18n::Message>,
    _ready: Task<()>,
}
impl Startup {
    fn new(ready: runtime::Readiness, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let window = window.window_handle();
        let task = cx.spawn(async move |this, cx| {
            let result = ready
                .await
                .unwrap_or_else(|_| Err(crate::tr!("startup.interrupted").into()));
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    match result {
                        Ok(ready) => {
                            let desktop = cx.new(|cx| Desktop::new(ready.client, window, cx));
                            #[cfg(all(windows, feature = "native-probe"))]
                            native_probe::connect(ready.probe, cx);
                            desktop.read(cx).focus.clone().focus(window, cx);
                            this.desktop = Some(desktop);
                        }
                        Err(error) => this.error = Some(crate::i18n::error(&error)),
                    }
                    cx.notify();
                })
            });
        });
        Self {
            desktop: None,
            error: None,
            _ready: task,
        }
    }
}
impl Render for Startup {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(desktop) = &self.desktop {
            return desktop.clone().into_any_element();
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(tokens::STARTUP_BACKGROUND))
            .text_color(rgb(tokens::STARTUP_INK))
            .p_8()
            .child(
                div().w_full().max_w(px(720.)).text_center().child(
                    self.error
                        .clone()
                        .unwrap_or_else(|| crate::tr!("startup.opening_library").into()),
                ),
            )
            .into_any_element()
    }
}
fn run() -> anyhow::Result<()> {
    #[cfg(not(all(windows, feature = "native-probe")))]
    anyhow::ensure!(
        std::env::args_os().len() == 1,
        "This desktop build does not accept measurement arguments"
    );
    #[cfg(all(windows, feature = "native-probe"))]
    let activate = !native_probe::arguments()?.no_activate;
    #[cfg(not(all(windows, feature = "native-probe")))]
    let activate = true;
    let Some(instance) = platform::instance::Instance::acquire(&runtime::data_directory()?)? else {
        return Ok(());
    };
    let instance = Arc::new(instance);
    let primary_instance = instance.clone();
    let (runtime, ready) = runtime::Runtime::launch()?;
    let runtime = Arc::new(std::sync::Mutex::new(Some(runtime)));
    let closing = runtime.clone();
    let search_history = search::history::HistoryStore::open(
        runtime::data_directory()?.join("search-history.json"),
    )?;
    let preferences = json_store::JsonStore::open(
        runtime::data_directory()?.join("preferences.json"),
        crate::tr!("preferences.interface_settings"),
    )?;
    let placement = json_store::JsonStore::open(
        runtime::data_directory()?.join("window.json"),
        crate::tr!("preferences.window_state"),
    )?;
    application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            menu::init(cx);
            cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
            preferences::init(preferences, cx);
            visibility::init(cx);
            cx.set_global(window_state::WindowState::new(placement));
            feedback::init(cx);
            cx.set_global(search_history);
            if let Err(error) =
                cx.text_system()
                    .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
                        "../assets/logo.ttf"
                    ))])
            {
                log::error!("Cannot register brand font: {error}");
            }
            cx.on_app_quit(move |_| {
                if let Some(runtime) = closing.lock().expect("application host poisoned").as_mut() {
                    runtime.request_shutdown();
                }
                async {}
            })
            .detach();
            let bounds = cx.global::<window_state::WindowState>().initial_bounds(cx);
            if let Err(error) = open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    focus: activate,
                    titlebar: None,
                    window_min_size: Some(size(px(960.), px(640.))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("Sumi");
                    if let Err(error) = platform::install(window, primary_instance, cx) {
                        log::error!("Cannot initialize native integration: {error:#}");
                        actions::dispatch(actions::Action::Quit, cx);
                    }
                    cx.new(|cx| Startup::new(ready, window, cx))
                },
            ) {
                log::error!("Cannot open native desktop: {error}");
                actions::dispatch(actions::Action::Quit, cx);
            }
            if activate {
                cx.activate(true);
            }
        });
    let owner = runtime.lock().expect("application host poisoned").take();
    if let Some(owner) = owner {
        owner.shutdown()?;
    }
    drop(instance);
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        log::error!("Sumi: {error:#}");
        #[cfg(all(windows, feature = "native-probe"))]
        if native_probe::no_activate_requested() {
            // A startup failure must not display an activating native dialog.
            eprintln!("Sumi: {error:#}");
            std::process::exit(1);
        }
        #[cfg(windows)]
        {
            let message: Vec<u16> = format!("Sumi could not start:\n{error:#}")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let title: Vec<u16> = "Sumi".encode_utf16().chain(Some(0)).collect();
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    std::ptr::null_mut(),
                    message.as_ptr(),
                    title.as_ptr(),
                    windows_sys::Win32::UI::WindowsAndMessaging::MB_OK
                        | windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
                );
            }
        }
        std::process::exit(1);
    }
}
