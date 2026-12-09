//! Text clocks wake at displayed second/lyric boundaries, independently of player chrome.
use super::*;
use gpui_kit::base::Button;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    BarTime,
    FullTime,
    Subtitle,
}

pub(super) struct OpenAbLoop;
pub(super) struct OpenSpeed;

pub(super) struct TimedText {
    playback: Arc<Playback>,
    lyrics: Arc<Vec<crate::lyric_content::LyricLine>>,
    kind: Kind,
    active: bool,
    visible: bool,
    compact: bool,
    ink: u32,
    text: [String; 2],
    subtitle: Subtitle,
    subtitle_motion: SubtitleMotion,
    wake: Option<(Instant, Task<()>)>,
    _updates: Task<()>,
    _visibility: Vec<Subscription>,
    _preferences: Subscription,
}

impl EventEmitter<OpenAbLoop> for TimedText {}
impl EventEmitter<OpenSpeed> for TimedText {}

impl TimedText {
    pub fn new(
        client: Arc<Client>,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let topics = crate::updates::PLAYBACK
            | if kind == Kind::Subtitle {
                crate::updates::LYRICS
            } else {
                0
            };
        let updates = client.updates.subscribe(topics);
        let source = client.clone();
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                let snapshot = source.state.snapshot();
                let playback = snapshot.playback.clone();
                let lyrics = (kind == Kind::Subtitle).then(|| snapshot.lyrics.lines.clone());
                if this
                    .update(cx, |this, cx| {
                        let ab_changed = this.playback.ab_loop != playback.ab_loop
                            || this.playback.speed != playback.speed;
                        this.playback = playback;
                        if ab_changed && this.kind != Kind::Subtitle && this.active && this.visible
                        {
                            cx.notify();
                        }
                        if let Some(lyrics) = lyrics {
                            this.lyrics = lyrics;
                        }
                        this.refresh(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            playback: Arc::new(Playback::default()),
            lyrics: Arc::default(),
            kind,
            active: false,
            visible: crate::visibility::is_visible(window, cx),
            compact: false,
            ink: 0,
            text: Default::default(),
            subtitle: Subtitle::default(),
            subtitle_motion: SubtitleMotion::default(),
            wake: None,
            _updates: task,
            _visibility: crate::visibility::observe(window, cx, |this, visible, cx| {
                this.visible = visible;
                this.subtitle_motion = SubtitleMotion::default();
                this.refresh(cx);
                if visible && this.active {
                    cx.notify();
                }
            }),
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::TimedText,
                cx,
                |this, cx| this.refresh(cx),
            ),
        }
    }

    pub fn configure(&mut self, active: bool, compact: bool, ink: u32, cx: &mut Context<Self>) {
        let changed = self.active != active || self.compact != compact || self.ink != ink;
        if self.active != active {
            self.subtitle_motion = SubtitleMotion::default();
        }
        self.active = active;
        self.compact = compact;
        self.ink = ink;
        if changed {
            self.refresh(cx);
            cx.notify();
        }
    }

    fn ab_tag(&self, id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        ab_badge(self.ink)
            .id(id)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(OpenAbLoop);
            }))
    }

    fn speed_tag(&self, id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        speed_badge(self.ink, self.playback.speed.effective.speed)
            .id(id)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(OpenSpeed);
            }))
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let preferences = cx.global::<crate::preferences::Preferences>();
        let position = self.playback.at(now);
        let next = if self.kind == Kind::Subtitle {
            let (subtitle, next) = if self.playback.playing && preferences.bar_lyrics {
                let offset = preferences.lyric_offsets.get(&self.playback);
                let clock = crate::lyric_clock::LyricClock::new(&self.playback, offset);
                let lyric_position = clock.at(now);
                let index = active_line(&self.lyrics, lyric_position);
                let mut next_word = None;
                let subtitle = index.and_then(|i| self.lyrics.get(i)).map_or_else(
                    || Subtitle::artist(self.playback.artist.clone()),
                    |line| {
                        let (text, highlight, deadline) =
                            subtitle(line, preferences.bar_lyric_mode, lyric_position);
                        next_word = deadline
                            .filter(|t| *t < clock.end())
                            .and_then(|time| clock.deadline(time));
                        Subtitle {
                            line_time: Some(line.time),
                            text,
                            highlighted_bytes: highlight,
                        }
                    },
                );
                let next_line = self
                    .lyrics
                    .get(index.map_or(0, |i| i + 1))
                    .filter(|line| line.time < clock.end())
                    .and_then(|line| clock.deadline(line.time));
                (subtitle, next_line.into_iter().chain(next_word).min())
            } else {
                (Subtitle::artist(self.playback.artist.clone()), None)
            };
            if self.subtitle != subtitle {
                self.subtitle = subtitle;
                if self.active && self.visible {
                    cx.notify();
                }
            }
            next
        } else {
            let format = preferences.time_format;
            let text = format.display(position, self.playback.duration);
            if self.text != text {
                self.text = text;
                if self.active && self.visible {
                    cx.notify();
                }
            }
            next_second(&self.playback, format, now)
        };
        let next = next.filter(|_| self.active && self.visible && self.playback.playing);
        if self.wake.as_ref().map(|(deadline, _)| *deadline) == next {
            return;
        }
        self.wake = next.map(|deadline| {
            (
                deadline,
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(deadline.saturating_duration_since(Instant::now()))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.wake = None;
                        this.refresh(cx);
                    });
                }),
            )
        });
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Subtitle {
    text: String,
    line_time: Option<f64>,
    highlighted_bytes: usize,
}

impl Subtitle {
    fn artist(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy)]
struct SubtitlePose {
    y: f32,
    opacity: f32,
}

impl SubtitlePose {
    const SETTLED: Self = Self { y: 0., opacity: 1. };
}

#[derive(Clone, Copy)]
enum SubtitlePhase {
    Leaving { start: Instant, from: SubtitlePose },
    Entering { start: Instant },
}

#[derive(Default)]
struct SubtitleMotion {
    displayed: Subtitle,
    phase: Option<SubtitlePhase>,
}

struct SubtitleFrame<'a> {
    subtitle: &'a Subtitle,
    y: f32,
    opacity: f32,
    animating: bool,
}

impl SubtitleMotion {
    fn sample(&mut self, target: &Subtitle, now: Instant, settle: bool) -> SubtitleFrame<'_> {
        const EXIT: Duration = Duration::from_millis(150);
        const ENTRY: Duration = Duration::from_millis(250);
        const DISTANCE: f32 = 4.;
        const EASE: Easing = Easing::CubicBezier {
            x1: 0.25,
            y1: 0.1,
            x2: 0.25,
            y2: 1.,
        };
        const ENTRY_SLIDE: Easing = Easing::CubicBezier {
            x1: 0.16,
            y1: 1.,
            x2: 0.3,
            y2: 1.,
        };

        if settle || self.displayed.text.is_empty() {
            self.displayed.clone_from(target);
            self.phase = None;
        }
        if let Some(SubtitlePhase::Leaving { start, from }) = self.phase {
            let elapsed = now.saturating_duration_since(start);
            if elapsed < EXIT {
                let progress = EASE.sample(elapsed.as_secs_f32() / EXIT.as_secs_f32());
                return self.frame(SubtitlePose {
                    y: from.y + (-DISTANCE - from.y) * progress,
                    opacity: from.opacity * (1. - progress),
                });
            }
            // A seek or another line boundary during the exit can replace the target.
            self.displayed.clone_from(target);
            self.phase = Some(SubtitlePhase::Entering {
                start: start + EXIT,
            });
        }

        let mut pose = SubtitlePose::SETTLED;
        if let Some(SubtitlePhase::Entering { start }) = self.phase {
            let elapsed = now.saturating_duration_since(start);
            if elapsed < ENTRY {
                let progress = elapsed.as_secs_f32() / ENTRY.as_secs_f32();
                pose = SubtitlePose {
                    y: DISTANCE * (1. - ENTRY_SLIDE.sample(progress)),
                    opacity: EASE.sample(progress),
                };
            } else {
                self.phase = None;
            }
        }
        if self.displayed.line_time == target.line_time && self.displayed.text == target.text {
            self.displayed.highlighted_bytes = target.highlighted_bytes;
        } else {
            self.phase = Some(SubtitlePhase::Leaving {
                start: now,
                from: pose,
            });
        }
        self.frame(pose)
    }

    fn frame(&self, pose: SubtitlePose) -> SubtitleFrame<'_> {
        SubtitleFrame {
            subtitle: &self.displayed,
            y: pose.y,
            opacity: pose.opacity,
            animating: self.phase.is_some(),
        }
    }
}

/// Word spans are UTF-8 byte ranges in the normalized display text.
fn subtitle(
    line: &crate::lyric_content::LyricLine,
    mode: crate::preferences::BarLyricMode,
    position: f64,
) -> (String, usize, Option<f64>) {
    use crate::preferences::BarLyricMode;
    if mode == BarLyricMode::Translation
        && let Some(translation) = line.translated.as_deref().filter(|s| !s.is_empty())
    {
        return (format!("{} · {translation}", line.text), 0, None);
    }
    let mut highlight = 0;
    let mut next = None;
    if mode == BarLyricMode::Word {
        for (bytes, word) in crate::lyric_content::word_spans(line) {
            if word.start_time > position {
                next = Some(word.start_time);
                break;
            }
            highlight = bytes.end;
        }
    }
    (line.text.clone(), highlight, next)
}

impl Render for TimedText {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let apple = self.kind == Kind::FullTime
            && cx.global::<crate::preferences::Preferences>().player_layout == PlayerLayout::Apple;
        let time_size = if apple {
            (f32::from(window.viewport_size().height) * 0.015).max(13.)
        } else {
            12.
        };
        let ink = self.ink;
        let time_button = |id: &'static str, text: String| {
            Button::new(id)
                .accessibility_label(crate::tr!("player.cycle_time_format"))
                .cursor_pointer()
                .rounded(px(6.))
                .hover(move |style| style.bg(tint(ink, 0.08)))
                .focus_visible(move |style| style.bg(tint(ink, 0.15)))
                .on_click(|_, _, cx| {
                    crate::preferences::change(cx, |p| p.time_format = p.time_format.next());
                })
                .child(text)
        };
        match self.kind {
            Kind::Subtitle => {
                let frame = self.subtitle_motion.sample(
                    &self.subtitle,
                    Instant::now(),
                    !self.active || !self.visible || cx.reduce_motion(),
                );
                if frame.animating {
                    window.request_animation_frame();
                }
                let line_height = px(if self.compact { 15. } else { 20. });
                div()
                    .h(line_height)
                    .w_full()
                    .min_w_0()
                    .child(
                        div()
                            .relative()
                            .top(px(frame.y))
                            .w_full()
                            .opacity(frame.opacity)
                            .text_size(px(if self.compact { 12. } else { 14. }))
                            .line_height(line_height)
                            .text_color(rgb(self.ink))
                            .truncate()
                            .child(
                                StyledText::new(frame.subtitle.text.clone()).with_highlights(
                                    (frame.subtitle.highlighted_bytes > 0).then(|| {
                                        (
                                            0..frame.subtitle.highlighted_bytes,
                                            HighlightStyle {
                                                color: Some(
                                                    rgb(crate::theme::colors(cx).accent).into(),
                                                ),
                                                ..Default::default()
                                            },
                                        )
                                    }),
                                ),
                            ),
                    )
                    .into_any_element()
            }
            Kind::BarTime => div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(if self.compact { 2. } else { 4. }))
                .flex_shrink_0()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(rgb(self.ink))
                .child(time_button(
                    "bar-time-format",
                    format!("{} / {}", self.text[0], self.text[1]),
                ))
                .when(
                    self.playback.ab_loop.enabled || !self.playback.speed.effective.bypass(),
                    |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(self.playback.ab_loop.enabled, |el| {
                                    el.child(self.ab_tag("bar-ab-loop", cx))
                                })
                                .when(!self.playback.speed.effective.bypass(), |el| {
                                    el.child(self.speed_tag("bar-speed", cx))
                                }),
                        )
                    },
                )
                .into_any_element(),
            Kind::FullTime => div()
                .when(!self.playback.speed.effective.bypass(), |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(24.))
                            .left(px(if self.playback.ab_loop.enabled {
                                42.
                            } else {
                                0.
                            }))
                            .child(self.speed_tag("full-speed", cx)),
                    )
                })
                .when(self.playback.ab_loop.enabled, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(24.))
                            .left_0()
                            .w(px(36.))
                            .flex()
                            .justify_center()
                            .child(self.ab_tag("full-ab-loop", cx)),
                    )
                })
                .size_full()
                .relative()
                .children([0, 1].map(|index| {
                    time_button(
                        if index == 0 {
                            "full-time-start"
                        } else {
                            "full-time-end"
                        },
                        self.text[index].clone(),
                    )
                    .absolute()
                    .when(index == 0, |el| el.left_0())
                    .when(index == 1, |el| el.right_0())
                    .when(!apple, |el| el.w(px(36.)).text_center())
                    .text_size(px(time_size))
                    .line_height(px(if apple { time_size * 1.5 } else { 20. }))
                    .text_color(tint(self.ink, 0.5))
                }))
                .into_any_element(),
        }
    }
}

fn ab_badge(ink: u32) -> Div {
    div()
        .px(px(4.))
        .rounded(px(3.))
        .bg(tint(ink, 0.12))
        .text_color(rgb(ink))
        .text_size(px(10.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .truncate()
        .child("AB")
}

fn speed_badge(ink: u32, speed: f32) -> Div {
    div()
        .px(px(4.))
        .rounded(px(3.))
        .bg(tint(ink, 0.12))
        .text_color(rgb(ink))
        .text_size(px(10.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .child(format!("{speed}x"))
}

fn next_second(
    playback: &Playback,
    format: crate::preferences::TimeFormat,
    now: Instant,
) -> Option<Instant> {
    if !playback.playing || playback.at(now) >= playback.duration {
        return None;
    }
    let position = playback.at(now);
    let current = (position.floor() + 1. - position).min(playback.duration - position);
    let remaining = playback.duration - position;
    let descending = (remaining - remaining.floor() + 0.001).min(remaining);
    let delay = match format {
        crate::preferences::TimeFormat::CurrentTotal => current,
        crate::preferences::TimeFormat::RemainingTotal => descending,
        crate::preferences::TimeFormat::CurrentRemaining => current.min(descending),
    };
    playback
        .anchor
        .checked_add(Duration::from_secs_f64(
            (position + delay - playback.position).max(0.) / playback.speed.effective_rate,
        ))
        .map(|deadline| deadline.max(now + Duration::from_millis(1)))
}

#[cfg(test)]
mod tests {
    use super::{Subtitle, SubtitleMotion, next_second};
    use crate::preferences::TimeFormat;
    use crate::service_adapter::state::Playback;
    use std::time::{Duration, Instant};

    #[test]
    fn subtitle_transition_exits_then_enters_the_latest_line() {
        let mut motion = SubtitleMotion::default();
        let start = Instant::now();
        let mut line = Subtitle {
            text: "again".into(),
            line_time: Some(1.),
            highlighted_bytes: 0,
        };
        assert!(!motion.sample(&line, start, false).animating);
        line.highlighted_bytes = 5;
        let frame = motion.sample(&line, start, false);
        assert_eq!(frame.subtitle.highlighted_bytes, 5);
        assert!(!frame.animating);

        line.line_time = Some(2.);
        assert!(motion.sample(&line, start, false).animating);
        let frame = motion.sample(&line, start + Duration::from_millis(75), false);
        assert_eq!(frame.subtitle.line_time, Some(1.));
        assert!(frame.y < 0. && (0. ..1.).contains(&frame.opacity));

        line.line_time = Some(3.);
        let frame = motion.sample(&line, start + Duration::from_millis(150), false);
        assert_eq!(frame.subtitle.line_time, Some(3.));
        assert_eq!((frame.y, frame.opacity), (4., 0.));
        let frame = motion.sample(&line, start + Duration::from_millis(400), false);
        assert_eq!((frame.y, frame.opacity), (0., 1.));
        assert!(!frame.animating);

        let artist = Subtitle::artist("Singer".into());
        let frame = motion.sample(&artist, start + Duration::from_millis(401), true);
        assert_eq!(frame.subtitle, &artist);
        assert!(!frame.animating);
    }
    #[test]
    fn subtitle_word_boundaries_use_utf8_offsets_and_translation_falls_back() {
        use crate::{
            lyric_content::{LyricLine, Word},
            preferences::BarLyricMode,
        };
        let line = LyricLine {
            time: 1.,
            end_time: Some(3.),
            text: "你好".into(),
            translated: Some("Hello".into()),
            roman: None,
            words: vec![
                Word {
                    text: "你".into(),
                    start_time: 1.,
                    end_time: 2.,
                    roman: None,
                    ruby: None,
                },
                Word {
                    text: "好".into(),
                    start_time: 2.,
                    end_time: 3.,
                    roman: None,
                    ruby: None,
                },
            ],
            speaker: None,
            background: vec![],
        };
        assert_eq!(
            super::subtitle(&line, BarLyricMode::Word, 1.),
            ("你好".into(), 3, Some(2.))
        );
        assert_eq!(
            super::subtitle(&line, BarLyricMode::Word, 2.),
            ("你好".into(), 6, None)
        );
        assert_eq!(
            super::subtitle(&line, BarLyricMode::Translation, 1.).0,
            "你好 · Hello"
        );
        let untimed = LyricLine {
            words: vec![],
            translated: None,
            ..line
        };
        assert_eq!(
            super::subtitle(&untimed, BarLyricMode::Translation, 1.).0,
            "你好"
        );
        assert_eq!(
            crate::lyric_content::estimated_word(&untimed, 5.)
                .unwrap()
                .end_time,
            3.
        );
    }

    #[test]
    fn fractional_remaining_and_seek_use_the_displayed_boundary() {
        let p = Playback {
            playing: true,
            position: 6.2,
            duration: 10.7,
            ..Default::default()
        };
        let now = p.anchor;
        let delay = |format| {
            next_second(&p, format, now)
                .unwrap()
                .duration_since(now)
                .as_secs_f64()
        };
        assert!((delay(TimeFormat::CurrentTotal) - 0.8).abs() < 1e-6);
        assert!((delay(TimeFormat::RemainingTotal) - 0.501).abs() < 1e-6);
        assert!((delay(TimeFormat::CurrentRemaining) - 0.501).abs() < 1e-6);
        let paused = Playback {
            playing: false,
            ..p.clone()
        };
        assert!(next_second(&paused, TimeFormat::CurrentTotal, now).is_none());
        assert!(next_second(&p, TimeFormat::CurrentTotal, now + Duration::from_secs(10)).is_none());
    }
}
