//! Stable transport controls have their own cache and input/motion owner.
use super::*;
use crate::assets::Icon;
use crate::model::{RepeatMode, ShuffleMode};
use crate::{actions, shortcuts::Action};
use gpui_kit::base::Selectable;

#[derive(Clone, PartialEq)]
struct State {
    playing: bool,
    heartbeat: bool,
    fm: bool,
    shuffle: ShuffleMode,
    repeat: RepeatMode,
}

pub(super) struct Transport {
    layout: TransportLayout,
    state: State,
    color: u32,
    _updates: Task<()>,
}
impl Transport {
    pub fn new(client: Arc<Client>, layout: TransportLayout, cx: &mut Context<Self>) -> Self {
        let updates = client.updates.subscribe(crate::updates::PLAYBACK);
        let playback = client.state.snapshot().playback.clone();
        let source = client.clone();
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                let playback = source.state.snapshot().playback.clone();
                if this
                    .update(cx, |this, cx| this.update_playback(&playback, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            layout,
            state: State::from_playback(&playback),
            color: 0,
            _updates: task,
        }
    }
    fn update_playback(&mut self, playback: &Playback, cx: &mut Context<Self>) {
        let next = State {
            playing: playback.playing,
            heartbeat: playback.heartbeat,
            fm: playback.fm.is_some(),
            shuffle: playback.shuffle,
            repeat: playback.repeat,
        };
        if self.state != next {
            self.state = next;
            cx.notify();
        }
    }
    pub fn configure(&mut self, layout: TransportLayout, color: u32, cx: &mut Context<Self>) {
        if self.layout != layout || self.color != color {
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
        let command = |id: &'static str, label: &str, icon: Icon, size: f32, action: Action| {
            circle((ElementId::from(prefix), id), label, icon, size, color)
                .glyph(size / 2.)
                .ripple(!full)
                .hover_fill(0.1)
                .on_click(move |_, _, cx| actions::dispatch(actions::Action::Shortcut(action), cx))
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
            .child(if self.state.fm || self.state.heartbeat {
                let fm = self.state.fm;
                circle(
                    (ElementId::from(prefix), "recommendation-mode"),
                    if fm {
                        "assets.recommend_less"
                    } else {
                        "assets.heart_mode"
                    },
                    if fm { Icon::HeartOff } else { Icon::HeartMode },
                    edge,
                    color,
                )
                .glyph(edge / 2.)
                .selected(!fm)
                .on_click(move |_, _, cx| {
                    crate::recommendations::run(
                        if fm {
                            crate::recommendations::Action::Trash
                        } else {
                            crate::recommendations::Action::Heartbeat { toggle: true }
                        },
                        cx,
                    );
                })
            } else {
                command(
                    "shuffle",
                    crate::model::shuffle_label_key(self.state.shuffle),
                    crate::model::shuffle_icon(self.state.shuffle),
                    edge,
                    Action::Shuffle,
                )
                .selected(self.state.shuffle == crate::model::ShuffleMode::On)
            })
            .child(
                command(
                    "previous",
                    "assets.previous",
                    Icon::SkipBack,
                    skip_edge,
                    Action::Previous,
                )
                .disabled(self.state.fm),
            )
            .child(
                command(
                    "play",
                    if self.state.playing {
                        "assets.pause"
                    } else {
                        "assets.play"
                    },
                    if self.state.playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    },
                    play_edge,
                    Action::TogglePlay,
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
            .child(command(
                "next",
                "assets.next",
                Icon::SkipForward,
                skip_edge,
                Action::Next,
            ))
            .child(
                command(
                    "repeat",
                    if self.state.fm {
                        "assets.endless_recommendations"
                    } else {
                        crate::model::repeat_label_key(self.state.repeat)
                    },
                    if self.state.fm {
                        Icon::Infinity
                    } else {
                        crate::model::repeat_icon(self.state.repeat)
                    },
                    edge,
                    Action::Repeat,
                )
                .selected(
                    !self.state.fm
                        && matches!(
                            self.state.repeat,
                            crate::model::RepeatMode::All | crate::model::RepeatMode::One
                        ),
                )
                .disabled(self.state.fm),
            )
    }
}

impl State {
    fn from_playback(playback: &Playback) -> Self {
        Self {
            playing: playback.playing,
            heartbeat: playback.heartbeat,
            fm: playback.fm.is_some(),
            shuffle: playback.shuffle,
            repeat: playback.repeat,
        }
    }
}
impl Render for Transport {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::TRANSPORT);
        self.content()
    }
}
