//! Stable transport controls have their own cache and input/motion owner.
use super::*;
use crate::assets::Icon;
use crate::service_adapter::state::{Playback, RepeatMode, ShuffleMode};
use crate::{actions, shortcuts::Action};
use gpui_kit::base::Selectable;

pub(crate) fn repeat_label_key(mode: RepeatMode) -> &'static str {
    match mode {
        RepeatMode::Off => "assets.repeat_off",
        RepeatMode::All => "assets.repeat_all",
        RepeatMode::One => "assets.repeat_one",
    }
}

pub(crate) const fn repeat_icon(mode: RepeatMode) -> Icon {
    match mode {
        RepeatMode::Off | RepeatMode::All => Icon::Repeat,
        RepeatMode::One => Icon::Repeat1,
    }
}

pub(crate) const fn shuffle_icon(mode: ShuffleMode) -> Icon {
    match mode {
        ShuffleMode::Off => Icon::PlayOrder,
        ShuffleMode::On => Icon::Shuffle,
    }
}

pub(crate) fn shuffle_label_key(mode: ShuffleMode) -> &'static str {
    match mode {
        ShuffleMode::Off => "assets.shuffle_off",
        ShuffleMode::On => "assets.shuffle_on",
    }
}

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
        let full = matches!(layout, TransportLayout::Full | TransportLayout::Apple(_));
        let compact = matches!(layout, TransportLayout::Compact);
        let apple = match layout {
            TransportLayout::Apple(column) => Some(column),
            _ => None,
        };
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
            let (icon, edge, glyph) = if let Some(column) = apple {
                let (icon, glyph) = match action {
                    Action::Previous => (Icon::AmRewind, column.skip_icon),
                    Action::Next => (Icon::AmForward, column.skip_icon),
                    Action::TogglePlay => (
                        if self.state.playing {
                            Icon::AmPause
                        } else {
                            Icon::AmPlay
                        },
                        column.play_icon,
                    ),
                    Action::Shuffle => (
                        if self.state.shuffle == ShuffleMode::On {
                            Icon::AmShuffleActive
                        } else {
                            Icon::AmShuffle
                        },
                        column.mode_icon,
                    ),
                    Action::Repeat if !self.state.fm => (
                        match self.state.repeat {
                            RepeatMode::Off => Icon::AmRepeat,
                            RepeatMode::All => Icon::AmRepeatActive,
                            RepeatMode::One => Icon::AmRepeatOne,
                        },
                        column.mode_icon,
                    ),
                    _ => (icon, column.mode_icon * 0.6),
                };
                (icon, column.button_size(), glyph.min(column.button_size()))
            } else {
                (icon, size, size / 2.)
            };
            circle((ElementId::from(prefix), id), label, icon, edge, color)
                .glyph(glyph)
                .ripple(!full)
                .hover_fill(0.1)
                .on_click(move |_, _, cx| actions::dispatch(actions::Action::Shortcut(action), cx))
        };
        div()
            .flex()
            .items_center()
            .when(apple.is_some(), |el| el.w_full().justify_between())
            .gap(px(if apple.is_some() {
                0.
            } else if full {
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
                    apple.map_or(edge, |column| column.button_size()),
                    color,
                )
                .glyph(apple.map_or(edge / 2., |column| column.mode_icon * 0.6))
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
                    shuffle_label_key(self.state.shuffle),
                    shuffle_icon(self.state.shuffle),
                    edge,
                    Action::Shuffle,
                )
                .selected(
                    apple.is_none()
                        && self.state.shuffle == crate::service_adapter::state::ShuffleMode::On,
                )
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
                .fill(if apple.is_some() { 0. } else { 0.16 })
                .hover_fill(if apple.is_some() { 0.1 } else { 0.22 }),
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
                        repeat_label_key(self.state.repeat)
                    },
                    if self.state.fm {
                        Icon::Infinity
                    } else {
                        repeat_icon(self.state.repeat)
                    },
                    edge,
                    Action::Repeat,
                )
                .selected(
                    apple.is_none()
                        && !self.state.fm
                        && matches!(
                            self.state.repeat,
                            crate::service_adapter::state::RepeatMode::All
                                | crate::service_adapter::state::RepeatMode::One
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

#[cfg(test)]
mod tests {
    use super::{repeat_label_key, shuffle_label_key};
    use crate::service_adapter::state::{RepeatMode, ShuffleMode};

    #[test]
    fn every_service_mode_has_a_presentation_label() {
        for (label, translated) in [
            (repeat_label_key(RepeatMode::Off), "不循环"),
            (repeat_label_key(RepeatMode::All), "列表循环"),
            (repeat_label_key(RepeatMode::One), "单曲循环"),
            (shuffle_label_key(ShuffleMode::Off), "随机关"),
            (shuffle_label_key(ShuffleMode::On), "随机开"),
        ] {
            assert_eq!(
                crate::i18n::text_in(label, crate::i18n::Locale::Chinese),
                translated
            );
        }
    }

    #[test]
    fn service_mode_json_names_remain_the_playback_wire_values() {
        assert_eq!(serde_json::to_value(RepeatMode::Off).unwrap(), "off");
        assert_eq!(serde_json::to_value(RepeatMode::All).unwrap(), "all");
        assert_eq!(serde_json::to_value(RepeatMode::One).unwrap(), "one");
        assert_eq!(serde_json::to_value(ShuffleMode::Off).unwrap(), "off");
        assert_eq!(serde_json::to_value(ShuffleMode::On).unwrap(), "on");
    }
}
