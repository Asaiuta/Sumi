//! Shared main-thread actions. Window-owning input callbacks defer dispatch so
//! view actions can borrow the main window through its handle.
use crate::{
    client::{Client, Command},
    model::Playback,
    shortcuts,
};
use gpui_kit::{AnyWindowHandle, App, Global, WeakEntity};
use std::{sync::Arc, time::Instant};

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Shortcut(shortcuts::Action),
    ShowWindow,
    DesktopLyricsSettings,
}

pub struct Controller {
    pub client: Arc<Client>,
    pub main: AnyWindowHandle,
    shell: WeakEntity<crate::shell::Shell>,
    player: WeakEntity<crate::player::PlayerView>,
    settings: WeakEntity<crate::settings::SettingsView>,
}
impl Global for Controller {}

pub fn init(
    client: Arc<Client>,
    main: AnyWindowHandle,
    shell: WeakEntity<crate::shell::Shell>,
    player: WeakEntity<crate::player::PlayerView>,
    settings: WeakEntity<crate::settings::SettingsView>,
    cx: &mut App,
) {
    cx.set_global(Controller {
        client,
        main,
        shell,
        player,
        settings,
    });
}

pub fn dispatch(action: Action, cx: &mut App) {
    if let Action::Shortcut(shortcut) = action {
        if shortcut == shortcuts::Action::DesktopLyrics {
            crate::desktop_lyrics::toggle(cx);
            return;
        }
        let owner = cx.global::<Controller>();
        let command = shortcut_command(
            shortcut,
            &owner
                .client
                .playback
                .lock()
                .expect("playback state poisoned"),
            Instant::now(),
        );
        if let Some(command) = command {
            owner.client.send(command);
            return;
        }
    }

    let owner = cx.global::<Controller>();
    let (main, shell, player, settings) = (
        owner.main,
        owner.shell.clone(),
        owner.player.clone(),
        owner.settings.clone(),
    );
    if let Err(error) = main.update(cx, |_, window, cx| match action {
        Action::ShowWindow => window.activate_window(),
        Action::DesktopLyricsSettings => {
            window.activate_window();
            let _ = shell.update(cx, |shell, cx| shell.open_external_lyrics(window, cx));
        }
        Action::Shortcut(shortcut) => match shortcut {
            shortcuts::Action::Settings => {
                let _ = settings.update(cx, |settings, cx| settings.open(window, cx));
            }
            shortcuts::Action::Search => {
                let _ = shell.update(cx, |shell, cx| shell.open_search(window, cx));
            }
            shortcuts::Action::OpenPlayer | shortcuts::Action::ClosePlayer => {
                let _ = player.update(cx, |player, cx| {
                    player.show_player(shortcut == shortcuts::Action::OpenPlayer, window, cx);
                });
            }
            shortcuts::Action::Queue => {
                let _ = player.update(cx, |player, cx| player.toggle_queue(window, cx));
            }
            _ => unreachable!("window-free shortcut already dispatched"),
        },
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
        | Action::OpenPlayer
        | Action::ClosePlayer
        | Action::Queue
        | Action::Search
        | Action::Settings => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!((gain - 0.95f64.powi(3)).abs() < 1e-10);
    }
}
