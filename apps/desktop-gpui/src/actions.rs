//! Shared main-thread actions. Window-owning input callbacks defer dispatch so
//! view actions can borrow the main window through its handle.
use crate::{
    service_adapter::state::Playback,
    service_adapter::{Client, Command},
    shortcuts,
};
use gpui_kit::{AnyWindowHandle, App, Global, WeakEntity};
use std::{sync::Arc, time::Instant};

#[derive(Clone, Debug)]
pub enum Action {
    Shortcut(shortcuts::Action),
    Play,
    Pause,
    SeekTo(f64),
    ShowWindow,
    HideWindow,
    RequestClose,
    Quit,
    Orpheus(crate::orpheus_protocol::Intent),
    SetRepeat(crate::service_adapter::state::RepeatMode),
    SetShuffle(crate::service_adapter::state::ShuffleMode),
    ToggleLike,
    DesktopLyricsSettings,
    Navigate(crate::navigation::Route),
    SongComments {
        title: String,
        artist: String,
        track_id: Option<sumi_application::TrackId>,
    },
    #[cfg(all(windows, feature = "native-probe"))]
    Probe(crate::native_probe::UiRequest),
}

pub struct Controller {
    pub client: Arc<Client>,
    pub main: AnyWindowHandle,
    shell: WeakEntity<crate::shell::Shell>,
    player: WeakEntity<crate::player::PlayerView>,
    settings: WeakEntity<crate::settings::SettingsView>,
    close: WeakEntity<crate::close::CloseDialog>,
}
impl Global for Controller {}

pub fn init(
    client: Arc<Client>,
    main: AnyWindowHandle,
    shell: WeakEntity<crate::shell::Shell>,
    player: WeakEntity<crate::player::PlayerView>,
    settings: WeakEntity<crate::settings::SettingsView>,
    close: WeakEntity<crate::close::CloseDialog>,
    cx: &mut App,
) {
    cx.set_global(Controller {
        client,
        main,
        shell,
        player,
        settings,
        close,
    });
}

pub fn dispatch(action: Action, cx: &mut App) {
    use crate::platform::{self, Request};
    match &action {
        Action::ShowWindow => return platform::request(Request::Show(None), cx),
        Action::HideWindow => return platform::request(Request::Hide, cx),
        Action::Quit => return platform::request(Request::Quit, cx),
        Action::DesktopLyricsSettings => {
            return platform::request(Request::Show(Some(action.clone())), cx);
        }
        Action::RequestClose => {
            let preferences = cx.global::<crate::preferences::Preferences>();
            if preferences.remember_close_choice {
                let action = match preferences.close_action {
                    crate::preferences::CloseAction::Quit => Action::Quit,
                    crate::preferences::CloseAction::Hide => Action::HideWindow,
                };
                return dispatch(action, cx);
            }
        }
        _ => {}
    }
    let Some(owner) = cx.try_global::<Controller>() else {
        return;
    };
    match &action {
        Action::Play | Action::Pause => {
            owner
                .client
                .send(Command::SetPlaying(matches!(action, Action::Play)));
            return;
        }
        Action::SeekTo(position) => {
            owner.client.send(Command::Seek(*position));
            return;
        }
        Action::SetRepeat(mode) => {
            owner.client.send(Command::Repeat(*mode));
            return;
        }
        Action::SetShuffle(mode) => {
            owner.client.send(Command::Shuffle(*mode));
            return;
        }
        Action::ToggleLike => {
            let client = owner.client.clone();
            let playback = client.state.snapshot().playback.clone();
            let track = crate::likes::playback_id(&playback);
            let result = match track {
                Some(crate::selection::TrackRef::Local(id)) => client.likes.toggle(id),
                Some(crate::selection::TrackRef::Online(id)) => client
                    .online_likes
                    .snapshot()
                    .user
                    .ok_or_else(|| {
                        anyhow::anyhow!(crate::tm!("actions.sign_in_to_your_music_service_first"))
                    })
                    .and_then(|user| client.online_likes.toggle(user, id)),
                None => return,
            };
            if let Err(error) = result {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
            }
            return;
        }
        _ => {}
    }
    if let Action::Shortcut(shortcut) = &action {
        if *shortcut == shortcuts::Action::DesktopLyrics {
            crate::external_lyrics::toggle_desktop(cx);
            return;
        }
        if *shortcut == shortcuts::Action::DynamicIsland {
            crate::external_lyrics::toggle_island(cx);
            return;
        }
        if *shortcut == shortcuts::Action::TaskbarLyrics {
            #[cfg(windows)]
            crate::external_lyrics::toggle_taskbar(cx);
            return;
        }
        let owner = cx.global::<Controller>();
        let snapshot = owner.client.state.snapshot();
        let command = shortcut_command(*shortcut, &snapshot.playback, Instant::now());
        if let Some(command) = command {
            owner.client.send(command);
            return;
        }
    }

    dispatch_view(action, cx);
}

pub(crate) fn dispatch_view(action: Action, cx: &mut App) {
    let Some(owner) = cx.try_global::<Controller>() else {
        return;
    };
    let (main, shell, player, settings, close) = (
        owner.main,
        owner.shell.clone(),
        owner.player.clone(),
        owner.settings.clone(),
        owner.close.clone(),
    );
    let client = owner.client.clone();
    if let Err(error) = main.update(cx, |_, window, cx| {
        #[cfg(all(windows, feature = "native-probe"))]
        if let Action::Probe(request) = &action {
            crate::native_probe::run_ui(request.clone(), &shell, &settings, &player, window, cx);
            return;
        }
        if let Err(error) = player.update(cx, |player, cx| player.dismiss_toolbox(window, cx)) {
            log::warn!("Could not dismiss the player toolbox before dispatch: {error}");
        }
        crate::menu::dismiss(window, cx);
        match action {
            Action::Navigate(ref route) => {
                if let Err(error) =
                    shell.update(cx, |shell, cx| shell.navigate(route.clone(), window, cx))
                {
                    log::warn!("Could not navigate to {route:?}: {error}");
                }
            }
            Action::SongComments {
                ref title,
                ref artist,
                track_id,
            } => {
                if let Err(error) = player.update(cx, |player, cx| {
                    player.open_track_comments(title, artist, track_id, window, cx)
                }) {
                    log::warn!("Could not open track comments: {error}");
                }
            }
            Action::Orpheus(intent) => {
                use crate::orpheus_protocol::Intent;
                match intent {
                    Intent::PlaySong(id) => client.play_online(sumi_application::TrackId::Ncm(id)),
                    Intent::OpenAlbum(id) => {
                        let route = crate::navigation::Route::ncm_collection(
                            crate::online::data::DetailRoute::new(
                                crate::online::data::CollectionKind::Album,
                                id,
                            ),
                        );
                        if let Err(error) =
                            shell.update(cx, |shell, cx| shell.navigate(route.clone(), window, cx))
                        {
                            log::warn!("Could not open Orpheus album {id}: {error}");
                        }
                    }
                    Intent::OpenPlaylist(id) => {
                        let route = crate::navigation::Route::ncm_collection(
                            crate::online::data::DetailRoute::new(
                                crate::online::data::CollectionKind::Playlist,
                                id,
                            ),
                        );
                        if let Err(error) =
                            shell.update(cx, |shell, cx| shell.navigate(route.clone(), window, cx))
                        {
                            log::warn!("Could not open Orpheus playlist {id}: {error}");
                        }
                    }
                }
            }
            Action::RequestClose => {
                if let Err(error) = close.update(cx, |close, cx| close.open(window, cx)) {
                    log::warn!("Could not open the close dialog: {error}");
                }
            }
            Action::DesktopLyricsSettings => {
                if let Err(error) =
                    shell.update(cx, |shell, cx| shell.open_external_lyrics(window, cx))
                {
                    log::warn!("Could not open desktop lyrics settings: {error}");
                }
            }
            Action::Shortcut(shortcut) => match shortcut {
                shortcuts::Action::Settings => {
                    if let Err(error) =
                        settings.update(cx, |settings, cx| settings.open(window, cx))
                    {
                        log::warn!("Could not open settings: {error}");
                    }
                }
                shortcuts::Action::FindInPage => {
                    if player
                        .read_with(cx, |player, _| player.covers_shell())
                        .unwrap_or(true)
                    {
                        return;
                    }
                    let _ = shell.update(cx, |shell, cx| shell.focus_page_filter(window, cx));
                }
                shortcuts::Action::Search => {
                    if let Err(error) = shell.update(cx, |shell, cx| shell.open_search(window, cx))
                    {
                        log::warn!("Could not open search: {error}");
                    }
                }
                shortcuts::Action::OpenPlayer | shortcuts::Action::ClosePlayer => {
                    if let Err(error) = player.update(cx, |player, cx| {
                        player.show_player(shortcut == shortcuts::Action::OpenPlayer, window, cx);
                    }) {
                        log::warn!("Could not update player visibility: {error}");
                    }
                }
                shortcuts::Action::Queue => {
                    if let Err(error) =
                        player.update(cx, |player, cx| player.toggle_queue(window, cx))
                    {
                        log::warn!("Could not toggle the playback queue: {error}");
                    }
                }
                _ => unreachable!("window-free shortcut already dispatched"),
            },
            _ => unreachable!("window-free action already dispatched"),
        }
    }) {
        log::warn!("Cannot dispatch {action:?} to the main window: {error}");
    }
}

fn shortcut_command(
    action: shortcuts::Action,
    playback: &Playback,
    now: Instant,
) -> Option<Command> {
    use shortcuts::Action;
    Some(match action {
        Action::TaskbarLyrics => return None,
        Action::TogglePlay => Command::TogglePlay,
        Action::Previous => Command::Previous,
        Action::Next => Command::Next,
        Action::Repeat => Command::CycleRepeat,
        Action::Shuffle => Command::ToggleShuffle,
        Action::SeekBack | Action::SeekForward => Command::Seek(
            (playback.at(now)
                + if action == Action::SeekForward {
                    5.
                } else {
                    -5.
                })
            .clamp(0., playback.duration.max(0.)),
        ),
        Action::VolumeUp | Action::VolumeDown => Command::Volume(crate::value_slider::volume_gain(
            crate::value_slider::volume_position(playback.volume)
                + if action == Action::VolumeUp {
                    0.05
                } else {
                    -0.05
                },
        )),
        Action::DesktopLyrics
        | Action::DynamicIsland
        | Action::OpenPlayer
        | Action::ClosePlayer
        | Action::Queue
        | Action::Search
        | Action::FindInPage
        | Action::Settings => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestRoot;

    impl gpui_kit::Render for TestRoot {
        fn render(
            &mut self,
            _window: &mut gpui_kit::Window,
            _cx: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div()
        }
    }

    #[test]
    fn stale_presentation_never_selects_absolute_toggle_targets() {
        let now = Instant::now();
        for playing in [false, true] {
            let playback = Playback {
                playing,
                ..Default::default()
            };
            for _ in 0..2 {
                assert!(matches!(
                    shortcut_command(shortcuts::Action::TogglePlay, &playback, now),
                    Some(Command::TogglePlay)
                ));
                assert!(matches!(
                    shortcut_command(shortcuts::Action::Repeat, &playback, now),
                    Some(Command::CycleRepeat)
                ));
                assert!(matches!(
                    shortcut_command(shortcuts::Action::Shuffle, &playback, now),
                    Some(Command::ToggleShuffle)
                ));
            }
        }
    }

    #[test]
    fn relative_seek_and_volume_preserve_bounds_and_gain_curve() {
        let now = Instant::now();
        let playback = Playback {
            duration: 3.,
            volume: 1.,
            ..Default::default()
        };
        assert!(matches!(
            shortcut_command(shortcuts::Action::SeekBack, &playback, now),
            Some(Command::Seek(0.))
        ));
        assert!(matches!(
            shortcut_command(shortcuts::Action::SeekForward, &playback, now),
            Some(Command::Seek(3.))
        ));
        assert!(matches!(
            shortcut_command(shortcuts::Action::VolumeUp, &playback, now),
            Some(Command::Volume(1.))
        ));
        let Some(Command::Volume(gain)) =
            shortcut_command(shortcuts::Action::VolumeDown, &playback, now)
        else {
            panic!("volume command");
        };
        assert!((gain - 0.95f64.powf(1.66)).abs() < 1e-10);
    }

    #[gpui_kit::test]
    fn orpheus_intent_dispatched_before_controller_initialization_is_lost(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{AppContext, WeakEntity};
        use sumi_application::application::{AppOptions, AppRuntime};

        let directory = std::env::temp_dir().join(format!(
            "sumi-orpheus-startup-dispatch-{}",
            rand::random::<u64>()
        ));
        let (mut runtime, services) =
            AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let client = Arc::new(Client::new(services).unwrap());
        let generation = client.begin_online_preparation();

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::menu::init(cx);
        });
        let main = cx.add_window(|window, cx| {
            let content = cx.new(|_| TestRoot);
            gpui_kit::base::Root::new(content, window, cx)
        });

        // The native owner can deliver the queued cold-start intent before
        // Startup has produced Desktop and installed actions::Controller.
        cx.update(|cx| {
            dispatch_view(
                Action::Orpheus(crate::orpheus_protocol::Intent::PlaySong(42)),
                cx,
            );
        });
        assert!(client.online_preparation_current(generation));

        cx.update(|cx| {
            cx.set_global(Controller {
                client: client.clone(),
                main: main.into(),
                shell: WeakEntity::new_invalid(),
                player: WeakEntity::new_invalid(),
                settings: WeakEntity::new_invalid(),
                close: WeakEntity::new_invalid(),
            });
        });
        cx.update(|cx| {
            dispatch_view(
                Action::Orpheus(crate::orpheus_protocol::Intent::PlaySong(42)),
                cx,
            );
        });

        assert!(!client.online_preparation_current(generation));
        client.request_shutdown();
        client.shutdown().unwrap();
        runtime.request_shutdown();
        runtime.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(directory);
    }
}
