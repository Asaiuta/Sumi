//! Stable transport controls have their own cache and input/motion owner.
use super::*;
use crate::model::{RepeatMode, ShuffleMode};
use gpui_kit::base::Selectable;

#[derive(Clone, PartialEq)]
struct State {
    playing: bool,
    shuffle: ShuffleMode,
    repeat: RepeatMode,
}

pub(super) struct Transport {
    client: Arc<Client>,
    layout: TransportLayout,
    state: State,
    color: u32,
}
impl Transport {
    pub fn new(client: Arc<Client>, layout: TransportLayout) -> Self {
        Self {
            client,
            layout,
            state: State {
                playing: false,
                shuffle: ShuffleMode::Off,
                repeat: RepeatMode::Off,
            },
            color: 0,
        }
    }
    pub fn configure(
        &mut self,
        playback: &Playback,
        layout: TransportLayout,
        color: u32,
        cx: &mut Context<Self>,
    ) {
        let next = State {
            playing: playback.playing,
            shuffle: playback.shuffle,
            repeat: playback.repeat,
        };
        if self.state != next || self.layout != layout || self.color != color {
            self.state = next;
            self.layout = layout;
            self.color = color;
            cx.notify();
        }
    }
    fn content(&self) -> Div {
        let layout = self.layout;
        let full = matches!(layout, TransportLayout::Full);
        let compact = matches!(layout, TransportLayout::Compact);
        let color = self.color;
        let edge = if full {
            36.
        } else if compact {
            32.
        } else {
            38.
        };
        let skip_edge = if compact { 34. } else { edge };
        let play_edge = if full || compact { 40. } else { 44. };
        let prefix = if full { "full" } else { "bar" };
        let command = |id: &'static str, label: &str, size: f32, cmd: Command| {
            let client = self.client.clone();
            circle((ElementId::from(prefix), id), label, size, color)
                .glyph(size / 2.)
                .ripple(!full)
                .hover_fill(0.1)
                .on_click(move |_, _, _| client.send(cmd.clone()))
        };
        div()
            .flex()
            .items_center()
            .gap(px(if full {
                12.
            } else if compact {
                0.
            } else {
                10.
            }))
            .child(
                command(
                    "shuffle",
                    self.state.shuffle.label(),
                    edge,
                    Command::Shuffle(self.state.shuffle.next_wire().into()),
                )
                .selected(self.state.shuffle.active()),
            )
            .child(command("previous", "上一首", skip_edge, Command::Previous))
            .child(
                command(
                    "play",
                    if self.state.playing {
                        "暂停"
                    } else {
                        "播放"
                    },
                    play_edge,
                    if self.state.playing {
                        Command::Pause
                    } else {
                        Command::Play
                    },
                )
                .mx(px(if full {
                    0.
                } else if compact {
                    2.
                } else {
                    4.
                }))
                .fill(0.16)
                .hover_fill(0.22),
            )
            .child(command("next", "下一首", skip_edge, Command::Next))
            .child(
                command(
                    "repeat",
                    self.state.repeat.label(),
                    edge,
                    Command::Repeat(self.state.repeat.next_wire().into()),
                )
                .selected(self.state.repeat.active()),
            )
    }
}
impl Render for Transport {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::TRANSPORT);
        self.content()
    }
}
