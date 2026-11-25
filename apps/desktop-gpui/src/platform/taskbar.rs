//! Event-driven taskbar controls; COM and icon ownership stay on the window thread.
use super::{
    native::OwnedIcon,
    tray::{self, Icon},
};
use crate::{actions, model::Playback, shortcuts::Action as Shortcut};
use anyhow::Result;
use windows::Win32::{
    Foundation::HWND,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    UI::{
        Shell::*,
        WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON},
    },
};

const FIRST_BUTTON: u32 = 0x5200;
const ICONS: [Icon; 6] = [
    Icon::Previous,
    Icon::Play,
    Icon::Pause,
    Icon::Next,
    Icon::Like,
    Icon::Unlike,
];

pub(super) fn click(wparam: usize) -> Option<actions::Action> {
    if (wparam >> 16) as u32 != THBN_CLICKED {
        return None;
    }
    match (wparam as u32 & 0xffff).checked_sub(FIRST_BUTTON)? {
        0 => Some(actions::Action::Shortcut(Shortcut::Previous)),
        1 => Some(actions::Action::Shortcut(Shortcut::TogglePlay)),
        2 => Some(actions::Action::Shortcut(Shortcut::Next)),
        3 => Some(actions::Action::ToggleLike),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Buttons {
    locale: crate::i18n::Locale,
    loaded: bool,
    playing: bool,
    liked: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Progress {
    None,
    Playing(u8),
    Paused(u8),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    buttons: Buttons,
    progress: Progress,
}
impl Snapshot {
    pub fn new(playback: &Playback, liked: bool, progress_enabled: bool) -> Self {
        let loaded = playback.file_path.is_some();
        let progress = if !progress_enabled
            || !loaded
            || !playback.duration.is_finite()
            || playback.duration <= 0.
            || !playback.position.is_finite()
        {
            Progress::None
        } else {
            let percent = (playback.position / playback.duration * 100.).clamp(0., 100.) as u8;
            if playback.playing {
                Progress::Playing(percent)
            } else if playback.paused {
                Progress::Paused(percent)
            } else {
                Progress::None
            }
        };
        Self {
            buttons: Buttons {
                locale: crate::i18n::Locale::current(),
                loaded,
                playing: playback.playing,
                liked,
            },
            progress,
        }
    }
}

pub(super) struct Taskbar {
    hwnd: HWND,
    shell: ITaskbarList3,
    registered: bool,
    icons: Option<(bool, [OwnedIcon; 6])>,
    sent: Option<Snapshot>,
}
impl Taskbar {
    pub fn new(hwnd: HWND) -> Result<Self> {
        // GPUI initializes the foreground thread's COM apartment.
        let shell: ITaskbarList3 =
            unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)? };
        unsafe { shell.HrInit()? };
        Ok(Self {
            hwnd,
            shell,
            registered: false,
            icons: None,
            sent: None,
        })
    }
    pub fn invalidate(&mut self) {
        self.registered = false;
        self.sent = None;
    }
    pub fn sync(&mut self, snapshot: Snapshot, dark: bool) -> Result<()> {
        let theme_changed = self
            .icons
            .as_ref()
            .is_none_or(|(previous, _)| *previous != dark);
        if theme_changed {
            let edge = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
            let load = |icon| OwnedIcon::png(tray::icon_bytes(icon, dark), edge);
            self.icons = Some((
                dark,
                [
                    load(ICONS[0])?,
                    load(ICONS[1])?,
                    load(ICONS[2])?,
                    load(ICONS[3])?,
                    load(ICONS[4])?,
                    load(ICONS[5])?,
                ],
            ));
        }
        let buttons = snapshot.buttons;
        if !self.registered || theme_changed || self.sent.is_none_or(|sent| sent.buttons != buttons)
        {
            let icons = &self.icons.as_ref().expect("taskbar icons loaded").1;
            let indices = [
                0,
                if buttons.playing { 2 } else { 1 },
                3,
                if buttons.liked { 4 } else { 5 },
            ];
            let labels = [
                crate::tr!("platform.previous_track"),
                if buttons.playing {
                    crate::tr!("assets.pause")
                } else {
                    crate::tr!("assets.play")
                },
                crate::tr!("platform.next_track"),
                if buttons.liked {
                    crate::tr!("platform.remove_from_liked_tracks")
                } else {
                    crate::tr!("platform.add_to_liked_tracks")
                },
            ];
            let entries = std::array::from_fn::<_, 4, _>(|index| {
                let mut button = THUMBBUTTON {
                    dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                    iId: FIRST_BUTTON + index as u32,
                    hIcon: icons[indices[index]].0,
                    dwFlags: if buttons.loaded {
                        THBF_ENABLED
                    } else {
                        THBF_DISABLED
                    },
                    ..Default::default()
                };
                for (target, value) in button.szTip.iter_mut().zip(labels[index].encode_utf16()) {
                    *target = value;
                }
                button
            });
            unsafe {
                if self.registered {
                    self.shell.ThumbBarUpdateButtons(self.hwnd, &entries)?;
                } else {
                    // Repeated shell-ready/show signals can refer to the same button.
                    self.shell
                        .ThumbBarAddButtons(self.hwnd, &entries)
                        .or_else(|_| self.shell.ThumbBarUpdateButtons(self.hwnd, &entries))?;
                    self.registered = true;
                }
            }
        }
        if self
            .sent
            .is_none_or(|sent| sent.progress != snapshot.progress)
        {
            let (state, percent) = match snapshot.progress {
                Progress::None => (TBPF_NOPROGRESS, None),
                Progress::Playing(percent) => (TBPF_NORMAL, Some(percent)),
                Progress::Paused(percent) => (TBPF_PAUSED, Some(percent)),
            };
            unsafe {
                self.shell.SetProgressState(self.hwnd, state)?;
                if let Some(percent) = percent {
                    self.shell
                        .SetProgressValue(self.hwnd, percent.into(), 100)?;
                }
            }
        }
        self.sent = Some(snapshot);
        Ok(())
    }
}
impl Drop for Taskbar {
    fn drop(&mut self) {
        unsafe {
            let _ = self.shell.SetProgressState(self.hwnd, TBPF_NOPROGRESS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_uses_percent_boundaries_and_clears_for_invalid_or_stopped_playback() {
        let mut playback = Playback {
            file_path: Some("fixture.wav".into()),
            playing: true,
            duration: 200.,
            position: 42.,
            ..Default::default()
        };
        let initial = Snapshot::new(&playback, false, true);
        assert_eq!(initial.progress, Progress::Playing(21));
        playback.position = 43.99;
        assert_eq!(Snapshot::new(&playback, false, true), initial);
        playback.position = 44.;
        assert_eq!(
            Snapshot::new(&playback, false, true).progress,
            Progress::Playing(22)
        );
        playback.playing = false;
        playback.paused = true;
        assert_eq!(
            Snapshot::new(&playback, true, true).progress,
            Progress::Paused(22)
        );
        assert_eq!(
            Snapshot::new(&playback, true, false).progress,
            Progress::None
        );
        playback.position = -1.;
        assert_eq!(
            Snapshot::new(&playback, false, true).progress,
            Progress::Paused(0)
        );
        playback.position = 300.;
        assert_eq!(
            Snapshot::new(&playback, false, true).progress,
            Progress::Paused(100)
        );
        for duration in [0., -1., f64::NAN, f64::INFINITY] {
            playback.duration = duration;
            assert_eq!(
                Snapshot::new(&playback, false, true).progress,
                Progress::None
            );
        }
        playback.duration = 200.;
        for position in [f64::NAN, f64::INFINITY] {
            playback.position = position;
            assert_eq!(
                Snapshot::new(&playback, false, true).progress,
                Progress::None
            );
        }
        playback.position = 42.;
        playback.paused = false;
        assert_eq!(
            Snapshot::new(&playback, false, true).progress,
            Progress::None
        );
        playback.playing = true;
        playback.apply_application_event(
            &sumi_app::application::messages::Event::LoadError("output unavailable".into()),
            std::time::Instant::now(),
        );
        assert_eq!(
            Snapshot::new(&playback, false, true).progress,
            Progress::None
        );
    }
    #[test]
    fn embedded_taskbar_icons_create_owned_windows_handles_in_both_themes() {
        for dark in [false, true] {
            for icon in ICONS {
                for edge in [16, 32] {
                    let handle = OwnedIcon::png(tray::icon_bytes(icon, dark), edge).unwrap();
                    assert!(!handle.0.is_invalid());
                }
            }
        }
    }

    #[test]
    fn clicks_only_accept_the_four_owned_thumbnail_buttons() {
        let command =
            |index: u32| ((THBN_CLICKED as usize) << 16) | (FIRST_BUTTON + index) as usize;
        assert!(matches!(
            click(command(0)),
            Some(actions::Action::Shortcut(Shortcut::Previous))
        ));
        assert!(matches!(
            click(command(1)),
            Some(actions::Action::Shortcut(Shortcut::TogglePlay))
        ));
        assert!(matches!(
            click(command(2)),
            Some(actions::Action::Shortcut(Shortcut::Next))
        ));
        assert!(matches!(
            click(command(3)),
            Some(actions::Action::ToggleLike)
        ));
        assert!(click(FIRST_BUTTON as usize).is_none());
        assert!(click(((THBN_CLICKED as usize) << 16) | (FIRST_BUTTON as usize - 1)).is_none());
        assert!(click(((THBN_CLICKED as usize) << 16) | (FIRST_BUTTON as usize + 4)).is_none());
        assert!(
            !Snapshot::new(&Playback::default(), false, true)
                .buttons
                .loaded
        );

        let online = Playback {
            file_path: Some("https://example.invalid/stream".into()),
            playing: true,
            duration: 120.,
            position: 30.,
            ..Default::default()
        };
        let snapshot = Snapshot::new(&online, false, true);
        assert!(snapshot.buttons.loaded);
        assert_eq!(snapshot.progress, Progress::Playing(25));
    }
}
