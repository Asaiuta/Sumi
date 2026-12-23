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
mod dynamic_island;
mod external_lyrics;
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
mod onboarding;
mod online;
mod online_likes;
mod online_playback;
mod online_track;
mod orpheus_protocol;
mod paged_list;
mod paint_scale;
mod palette;
mod performance_monitor;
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
pub(crate) mod software_update;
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
mod vcp;
mod visibility;
mod wallpaper;
mod window_chrome;
mod window_state;
mod workers;

use gpui_kit::{prelude::FluentBuilder, *};
use std::sync::Arc;

struct Desktop {
    shell: Entity<shell::Shell>,
    recognition: Entity<recognition::RecognitionDialog>,
    sidebar_config: Entity<sidebar_config::Config>,
    header: Entity<shell::WindowHeader>,
    player: Entity<player::PlayerView>,
    settings: Entity<settings::SettingsView>,
    wallpaper: Entity<wallpaper::Wallpaper>,
    onboarding: Option<Entity<onboarding::Wizard>>,
    _onboarding_completed: Option<Subscription>,
    update_dialog: Entity<software_update::UpdateDialog>,
    close: Entity<close::CloseDialog>,
    _player_navigation: Subscription,
    _visibility: Vec<Subscription>,
    _appearance: Subscription,
    _wallpaper: Subscription,
    _external_preferences: Vec<Subscription>,
    _lyric_library: Subscription,
    _lyric_exclusion: Subscription,
    _lyric_resolution: Subscription,
    _lyric_processing: Subscription,
    covers: Arc<cover_cache::CoverCache>,
    hidden_cover_trim: Option<Task<()>>,
    _covers: Task<()>,
    focus: FocusHandle,
    _bounds: Subscription,
    _placement_errors: Task<()>,
}
impl Desktop {
    fn new(
        client: Arc<service_adapter::Client>,
        updater: software_update::Updater,
        show_onboarding: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        feedback::connect(client.feedback.clone(), window, cx);
        client.configure_lyrics(&cx.global::<preferences::Preferences>().local_lyrics);
        client.configure_lyric_exclusion(&cx.global::<preferences::Preferences>().lyric_exclusion);
        client
            .configure_lyric_resolution(&cx.global::<preferences::Preferences>().lyric_resolution);
        client.configure_lyric_processing(cx.global::<preferences::Preferences>().lyric_processing);
        let exclusion_client = client.clone();
        let lyric_exclusion =
            preferences::observe(preferences::Scope::LyricExclusion, cx, move |_, cx| {
                exclusion_client.configure_lyric_exclusion(
                    &cx.global::<preferences::Preferences>().lyric_exclusion,
                );
            });
        let resolution_client = client.clone();
        let lyric_resolution =
            preferences::observe(preferences::Scope::LyricResolution, cx, move |_, cx| {
                resolution_client.configure_lyric_resolution(
                    &cx.global::<preferences::Preferences>().lyric_resolution,
                );
            });
        let processing_client = client.clone();
        let lyric_processing =
            preferences::observe(preferences::Scope::LyricProcessing, cx, move |_, cx| {
                processing_client.configure_lyric_processing(
                    cx.global::<preferences::Preferences>().lyric_processing,
                );
            });
        let wallpaper = cx.new(|cx| wallpaper::Wallpaper::new(window, cx));
        cx.set_global(wallpaper::Handle(wallpaper.clone()));
        let wallpaper_subscription = cx.observe(&wallpaper, |_, _, cx| cx.notify());
        let lyric_client = client.clone();
        let lyric_library =
            preferences::observe(preferences::Scope::LyricLibrary, cx, move |_, cx| {
                lyric_client
                    .configure_lyrics(&cx.global::<preferences::Preferences>().local_lyrics);
            });
        let sources = cx.new(|_| media_sources::Sources::new(client.clone()));
        let update_dialog = cx.new(|cx| software_update::UpdateDialog::new(updater, cx));
        let settings = cx.new(|cx| {
            settings::SettingsView::new(
                client.clone(),
                sources.clone(),
                update_dialog.clone(),
                window,
                cx,
            )
        });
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
        let onboarding = show_onboarding.then(|| {
            let roots = shell.read(cx).root_manager(cx);
            cx.new(|cx| onboarding::Wizard::new(roots, cx))
        });
        let onboarding_completed = onboarding.as_ref().map(|wizard| {
            cx.subscribe_in(
                wizard,
                window,
                |this, _, _: &onboarding::Completed, window, cx| {
                    this.onboarding = None;
                    window.focus(&this.focus, cx);
                    this.update_dialog
                        .update(cx, |dialog, cx| dialog.check_on_startup(window, cx));
                    cx.notify();
                },
            )
        });
        let header = cx.new(|cx| shell::WindowHeader::new(&shell, cx));
        let player =
            cx.new(|cx| player::PlayerView::new(client.clone(), settings.clone(), window, cx));
        settings.update(cx, |settings, cx| {
            settings.attach_player(player.downgrade(), cx);
        });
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
        actions::init(
            client.clone(),
            window.window_handle(),
            shell.downgrade(),
            player.downgrade(),
            settings.downgrade(),
            close.downgrade(),
            cx,
        );
        external_lyrics::init(cx);
        performance_monitor::init(window.window_handle(), cx);
        platform::connect(client.clone(), cx);
        if !show_onboarding {
            update_dialog.update(cx, |this, cx| this.check_on_startup(window, cx));
        }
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
        let cover_cache = client.covers.clone();
        let covers = client.covers.observe(window, cx);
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
            shell,
            recognition,
            sidebar_config,
            header,
            player,
            settings,
            wallpaper,
            onboarding,
            _onboarding_completed: onboarding_completed,
            update_dialog,
            close,
            _player_navigation: player_navigation,
            _lyric_library: lyric_library,
            _lyric_exclusion: lyric_exclusion,
            _lyric_resolution: lyric_resolution,
            _lyric_processing: lyric_processing,
            _visibility: visibility::observe(window, cx, |this, visible, cx| {
                if visible {
                    this.hidden_cover_trim = None;
                } else {
                    this.covers.trim_unused();
                    this.hidden_cover_trim = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(30))
                            .await;
                        let _ = this.update(cx, |this, _| {
                            this.hidden_cover_trim = None;
                            this.covers.release_all_while_hidden();
                        });
                    }));
                }
                cx.notify();
            }),
            _appearance: appearance,
            _wallpaper: wallpaper_subscription,
            _external_preferences: vec![
                preferences::observe(preferences::Scope::DesktopLyrics, cx, |_, cx| {
                    external_lyrics::sync(cx);
                    cx.notify();
                }),
                preferences::observe(preferences::Scope::DynamicIsland, cx, |_, cx| {
                    external_lyrics::sync(cx);
                    cx.notify();
                }),
                #[cfg(windows)]
                preferences::observe(preferences::Scope::TaskbarLyrics, cx, |_, cx| {
                    external_lyrics::sync(cx);
                    cx.notify();
                }),
            ],
            covers: cover_cache,
            hidden_cover_trim: None,
            _covers: covers,
            focus: cx.focus_handle(),
            _bounds: cx.observe_window_bounds(window, |_, window, cx| {
                window_state::WindowState::capture(window, cx)
            }),
            _placement_errors: placement_errors,
        }
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::DESKTOP);
        // This uncached window owner runs for every route, including account
        // popups and lists whose content may be replayed from sibling caches.
        if !visibility::is_visible(window, cx) {
            return div().size_full().into_any_element();
        }
        if let Some(wizard) = &self.onboarding {
            return div()
                .size_full()
                .relative()
                .child(wizard.clone())
                .child(cx.global::<feedback::Feedback>().0.clone())
                .into_any_element();
        }
        performance_monitor::record_main_render(cx);
        let covered = self.player.read(cx).covers_shell();
        let player_slot_height = self.player.read(cx).shell_slot_height();
        let wallpaper_active = theme::wallpaper_active(cx);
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
            .bg(if wallpaper_active {
                rgba(0x00000000)
            } else {
                rgb(crate::theme::colors(cx).page)
            })
            .child(self.wallpaper.clone())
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
            .child(
                self.player.clone().independently_cached(
                    StyleRefinement::default()
                        .w_full()
                        .h(player_slot_height)
                        .flex_shrink_0(),
                ),
            )
            .child(self.recognition.clone())
            .child(
                self.settings
                    .clone()
                    .cached(StyleRefinement::default().absolute().size_full()),
            )
            .child(self.sidebar_config.clone())
            .child(self.update_dialog.clone())
            .child(cx.global::<feedback::Feedback>().0.clone())
            .child(self.close.clone())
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
                            let show_onboarding =
                                !cx.global::<preferences::Preferences>().onboarding_completed;
                            #[cfg(all(windows, feature = "native-probe"))]
                            let show_onboarding = show_onboarding && ready.probe.is_none();
                            let desktop = cx.new(|cx| {
                                Desktop::new(
                                    ready.client,
                                    ready.updater,
                                    show_onboarding,
                                    window,
                                    cx,
                                )
                            });
                            #[cfg(all(windows, feature = "native-probe"))]
                            native_probe::connect(ready.probe, cx);
                            let desktop_view = desktop.read(cx);
                            let focus = desktop_view.onboarding.as_ref().map_or_else(
                                || desktop_view.focus.clone(),
                                |wizard| wizard.read(cx).focus_handle(),
                            );
                            window.focus(&focus, cx);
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
    let activation = orpheus_protocol::activation_argument(std::env::args_os().skip(1))?;
    let activation_intent = activation
        .as_ref()
        .and_then(orpheus_protocol::ActivationRequest::intent);
    #[cfg(not(all(windows, feature = "native-probe")))]
    anyhow::ensure!(
        activation.is_some() || std::env::args_os().len() == 1,
        "This desktop build does not accept measurement arguments"
    );
    #[cfg(all(windows, feature = "native-probe"))]
    let activate = if activation.is_some() {
        true
    } else {
        !native_probe::arguments()?.no_activate
    };
    #[cfg(not(all(windows, feature = "native-probe")))]
    let activate = true;
    let data_directory = runtime::data_directory()?;
    let Some(instance) = platform::instance::Instance::acquire_with_activation(
        &data_directory,
        activation.as_ref(),
    )?
    else {
        return Ok(());
    };
    let preferences_path = data_directory.join("preferences.json");
    let instance = Arc::new(instance);
    let primary_instance = instance.clone();
    let initial_orpheus = activation_intent;
    let (runtime, ready) = runtime::Runtime::launch()?;
    let runtime = Arc::new(std::sync::Mutex::new(Some(runtime)));
    let closing = runtime.clone();
    let search_history = search::history::HistoryStore::open(
        runtime::data_directory()?.join("search-history.json"),
    )?;
    let preferences: json_store::JsonStore<preferences::Preferences> = json_store::JsonStore::open(
        preferences_path,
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
            let protocol_enabled = cfg!(windows)
                && cx
                    .global::<preferences::Preferences>()
                    .orpheus_protocol_enabled;
            let protocol_error = match platform::set_orpheus_protocol_enabled(protocol_enabled) {
                Ok(()) => None,
                Err(error) => {
                    log::warn!("Cannot reconcile the Orpheus protocol registration: {error:#}");
                    if protocol_enabled {
                        preferences::change(cx, |p| p.orpheus_protocol_enabled = false);
                    }
                    Some(crate::i18n::error(&error))
                }
            };
            visibility::init(cx);
            cx.set_global(window_state::WindowState::new(placement));
            feedback::init(cx);
            #[cfg(windows)]
            if let Some(error) = protocol_error {
                crate::feedback::show(error, true, cx);
            }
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
            let opening = open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    focus: activate,
                    titlebar: None,
                    #[cfg(windows)]
                    opaque_fullscreen: true,
                    window_min_size: Some(size(px(960.), px(640.))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("Sumi");
                    if let Err(error) =
                        platform::install(window, primary_instance, initial_orpheus, cx)
                    {
                        log::error!("Cannot initialize native integration: {error:#}");
                        actions::dispatch(actions::Action::Quit, cx);
                    }
                    cx.new(|cx| Startup::new(ready, window, cx))
                },
            );
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    log::error!("Cannot open native desktop: {error}");
                    cx.update(|cx| actions::dispatch(actions::Action::Quit, cx));
                } else if activate {
                    cx.update(|cx| cx.activate(true));
                }
            })
            .detach();
        });
    let owner = runtime.lock().expect("application host poisoned").take();
    let shutdown = owner.map_or(Ok(()), |owner| owner.shutdown());
    drop(instance);
    if let Err(error) = software_update::launch_pending_installer() {
        log::error!("{error}");
        #[cfg(windows)]
        show_error(&error);
    }
    shutdown
}
fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == sumi_vcp::NODE_ARG)
    {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .and_then(|runtime| {
                let result = runtime.block_on(sumi_vcp::run_node());
                runtime.shutdown_timeout(std::time::Duration::from_millis(100));
                result.map_err(std::io::Error::other)
            });
        std::process::exit(i32::from(result.is_err()));
    }
    if let Err(error) = run() {
        log::error!("Sumi: {error:#}");
        #[cfg(all(windows, feature = "native-probe"))]
        if native_probe::no_activate_requested() {
            // A startup failure must not display an activating native dialog.
            eprintln!("Sumi: {error:#}");
            std::process::exit(1);
        }
        #[cfg(windows)]
        show_error(&format!("Sumi could not start:\n{error:#}"));
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn show_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let message: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "Sumi".encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
