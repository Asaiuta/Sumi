use super::*;
use crate::shortcuts::Action;
impl PlayerView {
    pub fn shortcut(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let command = match action {
            Action::TogglePlay => Some(if self.playback.playing {
                Command::Pause
            } else {
                Command::Play
            }),
            Action::Previous => Some(Command::Previous),
            Action::Next => Some(Command::Next),
            Action::SeekBack | Action::SeekForward => Some(Command::Seek(
                (self.playback.at(Instant::now())
                    + if action == Action::SeekForward {
                        5.
                    } else {
                        -5.
                    })
                .clamp(0., self.playback.duration.max(0.)),
            )),
            Action::VolumeUp | Action::VolumeDown => {
                Some(Command::Volume(crate::value_slider::volume_gain(
                    crate::value_slider::volume_position(self.playback.volume)
                        + if action == Action::VolumeUp {
                            0.05
                        } else {
                            -0.05
                        },
                )))
            }
            Action::Repeat => Some(Command::Repeat(self.playback.repeat.next_wire().into())),
            Action::Shuffle => Some(Command::Shuffle(self.playback.shuffle.next_wire().into())),
            Action::DesktopLyrics => {
                crate::desktop_lyrics::toggle(cx);
                None
            }
            Action::OpenPlayer | Action::ClosePlayer => {
                if self.playback.file_path.is_some() {
                    self.mode(action == Action::OpenPlayer, cx);
                    self.focus.focus(window, cx);
                }
                None
            }
            Action::Queue => {
                self.set_queue(!self.queue, window, cx);
                None
            }
            _ => None,
        };
        if let Some(command) = command {
            self.client.send(command);
        }
    }
}
