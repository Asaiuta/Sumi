//! SPlayer-aligned taskbar lyric motion in the opt-in native feasibility probe.
use crate::{
    assets::Icon,
    controls::tint,
    lyric_content::{LyricLine, Word},
    service_adapter::{Client, Lyrics, state::Playback},
    theme::tokens,
    typography,
};
use gpui_kit::{
    base::{
        Button,
        motion::{self, Easing, Transition},
    },
    prelude::FluentBuilder,
    *,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

const LINE_MOTION: Duration = Duration::from_millis(400);
const PRIMARY_SIZE: f32 = 14.;
const SECONDARY_SIZE: f32 = PRIMARY_SIZE * 0.82;
const LINE_HEIGHT: f32 = PRIMARY_SIZE * 1.4;
const ROW_TOPS: [f32; 2] = [0., 21.];
const RAMP_HALF_WIDTH: f32 = 2.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Primary,
    Secondary,
}

#[derive(Clone, PartialEq)]
struct DisplayItem {
    key: String,
    text: String,
    role: Role,
    line_start: f64,
    line_end: f64,
    activated_at: f64,
    highlight_words: Vec<Word>,
    timing_words: Vec<Word>,
}

impl DisplayItem {
    fn is_word_timed(&self) -> bool {
        self.highlight_words.len() > 1
            && self
                .highlight_words
                .iter()
                .any(|word| word.end_time > word.start_time)
    }

    fn font_scale(&self) -> f32 {
        match self.role {
            Role::Primary => 1.,
            Role::Secondary => SECONDARY_SIZE / PRIMARY_SIZE,
        }
    }
}

#[derive(Clone, Copy)]
struct Pose {
    top: f32,
    scale: f32,
    opacity: f32,
}

struct AnimatedRow {
    item: DisplayItem,
    geometry: Rc<TextGeometry>,
    from: Pose,
    target: Pose,
    started: Instant,
    exiting: bool,
}

#[derive(Clone)]
struct WordSpan {
    bytes: Range<usize>,
    start: f64,
    end: f64,
    x: f32,
    width: f32,
}

struct Glyph {
    position: Point<Pixels>,
    font: FontId,
    id: GlyphId,
    emoji: bool,
    word: Option<usize>,
}

struct TextGeometry {
    glyphs: Vec<Glyph>,
    words: Vec<WordSpan>,
    width: f32,
    height: f32,
}

struct TextPaint {
    origin: Point<Pixels>,
    scale: f32,
    line_start: f64,
    position: f64,
    karaoke: bool,
    is_light: bool,
    plain_ink: Hsla,
}

struct GlyphClip<'a> {
    mask: Bounds<Pixels>,
    origin: Point<Pixels>,
    glyph: &'a Glyph,
    glyph_size: Pixels,
    color: Hsla,
    left: Pixels,
    right: Pixels,
}

struct ContentFrame<'a> {
    position: f64,
    duration: f64,
    title: &'a str,
    artist: &'a str,
    lines: &'a [LyricLine],
    matched: bool,
    track_identity: Option<String>,
    seek_revision: u64,
}

impl TextGeometry {
    fn new(text: &str, words: &[Word], window: &Window) -> Self {
        let text: SharedString = text.to_owned().into();
        let mut font = window.text_style().font();
        font.family = "Segoe UI".into();
        let runs = typography::runs(&text, font.clone(), rgb(tokens::WHITE).into());
        let shaped = window
            .text_system()
            .shape_line(text.clone(), px(PRIMARY_SIZE), &runs, None);
        let system = window.text_system();
        let ascent = runs
            .iter()
            .map(|run| system.ascent(system.resolve_font(&run.font), px(PRIMARY_SIZE)))
            .map(f32::from)
            .fold(
                f32::from(system.ascent(system.resolve_font(&font), px(PRIMARY_SIZE))),
                f32::max,
            )
            .round();
        let descent = runs
            .iter()
            .map(|run| {
                f32::from(system.descent(system.resolve_font(&run.font), px(PRIMARY_SIZE))).abs()
            })
            .fold(
                f32::from(system.descent(system.resolve_font(&font), px(PRIMARY_SIZE))).abs(),
                f32::max,
            )
            .round();

        let joined_words = words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<String>();
        let mut spans = Vec::new();
        let mut byte_start = 0;
        if joined_words == text.as_ref() {
            for word in words {
                let byte_end = byte_start + word.text.len();
                let x = f32::from(shaped.x_for_index(byte_start));
                spans.push(WordSpan {
                    bytes: byte_start..byte_end,
                    start: word.start_time,
                    end: word.end_time,
                    x,
                    width: f32::from(shaped.x_for_index(byte_end)) - x,
                });
                byte_start = byte_end;
            }
        }
        let glyphs = shaped
            .runs
            .iter()
            .flat_map(|run| {
                let spans = &spans;
                run.glyphs.iter().map(move |glyph| Glyph {
                    position: glyph.position + point(px(0.), px(ascent)),
                    font: run.font_id,
                    id: glyph.id,
                    emoji: glyph.is_emoji,
                    word: spans
                        .iter()
                        .position(|span| span.bytes.contains(&glyph.index)),
                })
            })
            .collect();
        Self {
            glyphs,
            words: spans,
            width: f32::from(shaped.width()),
            height: ascent + descent,
        }
    }

    fn paint(&self, frame: TextPaint, window: &mut Window) {
        let TextPaint {
            origin,
            scale,
            line_start,
            position,
            karaoke,
            is_light,
            plain_ink,
        } = frame;
        let mask = window.content_mask().bounds;
        let primary = if is_light { 0x1a1a1a } else { tokens::WHITE };
        let unplayed = tint(
            if is_light {
                tokens::BLACK
            } else {
                tokens::WHITE
            },
            if is_light { 0.62 } else { 0.5 },
        );
        for glyph in &self.glyphs {
            let at = origin + glyph.position * scale;
            if glyph.emoji {
                let _ = window.paint_emoji(at, glyph.font, glyph.id, px(PRIMARY_SIZE * scale));
                continue;
            }
            let Some(span) = glyph.word.and_then(|index| self.words.get(index)) else {
                Self::paint_glyph(window, mask, at, glyph, px(PRIMARY_SIZE * scale), plain_ink);
                continue;
            };
            if !karaoke {
                Self::paint_glyph(window, mask, at, glyph, px(PRIMARY_SIZE * scale), plain_ink);
                continue;
            }

            Self::paint_glyph(window, mask, at, glyph, px(PRIMARY_SIZE * scale), unplayed);
            let progress = word_sweep_progress(span.start, span.end, line_start, position);
            let boundary = origin.x + px((span.x + (span.width + 4.) * progress) * scale);
            let word_start = origin.x + px(span.x * scale);
            Self::paint_clipped(
                window,
                GlyphClip {
                    mask,
                    origin: at,
                    glyph,
                    glyph_size: px(PRIMARY_SIZE * scale),
                    color: rgb(primary).into(),
                    left: word_start,
                    right: boundary - px(RAMP_HALF_WIDTH * scale),
                },
            );
            for band in 0..4 {
                let left = boundary + px((band as f32 - 2.) * scale);
                let right = boundary + px((band as f32 - 1.) * scale);
                let amount = (band as f32 + 0.5) / 4.;
                Self::paint_clipped(
                    window,
                    GlyphClip {
                        mask,
                        origin: at,
                        glyph,
                        glyph_size: px(PRIMARY_SIZE * scale),
                        color: interpolate_rgb(
                            primary,
                            if is_light { 0x000000 } else { 0xffffff },
                            amount,
                        ),
                        left,
                        right,
                    },
                );
            }
        }
    }

    fn paint_glyph(
        window: &mut Window,
        mask: Bounds<Pixels>,
        origin: Point<Pixels>,
        glyph: &Glyph,
        glyph_size: Pixels,
        color: Hsla,
    ) {
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            let _ = window.paint_glyph(origin, glyph.font, glyph.id, glyph_size, color);
        });
    }

    fn paint_clipped(window: &mut Window, clip: GlyphClip<'_>) {
        let GlyphClip {
            mask,
            origin,
            glyph,
            glyph_size,
            color,
            left,
            right,
        } = clip;
        let left = left.max(mask.left());
        let right = right.min(mask.right());
        if right <= left {
            return;
        }
        let clip = Bounds::new(
            point(left, mask.top()),
            size(right - left, mask.size.height),
        );
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            let _ = window.paint_glyph(origin, glyph.font, glyph.id, glyph_size, color);
        });
    }
}

fn interpolate_rgb(from: u32, to: u32, amount: f32) -> Hsla {
    let channel = |shift| {
        let from = ((from >> shift) & 255_u32) as f32;
        let to = ((to >> shift) & 255_u32) as f32;
        (from + (to - from) * amount).round() as u32
    };
    rgb((channel(16) << 16) | (channel(8) << 8) | channel(0)).into()
}

fn word_sweep_progress(start: f64, end: f64, line_start: f64, position: f64) -> f32 {
    // lyric-kit uses milliseconds; playback's shared lyric clock uses seconds.
    let duration = (end - start).abs().max(0.001);
    let pre_roll = 0.08_f64.min(duration * 0.3);
    let adjusted_start = line_start.max(start - pre_roll);
    let adjusted_duration = (end - adjusted_start).max(0.001);
    ((position - adjusted_start) / adjusted_duration).clamp(0., 1.) as f32
}

fn horizontal_offset(item: &DisplayItem, position: f64, distance: f32, viewport: f32) -> f32 {
    if distance <= 0.5 {
        return 0.;
    }
    let words = &item.timing_words;
    let has_timing = words.len() > 1 && words.iter().any(|word| word.end_time > word.start_time);
    if has_timing {
        let total_chars: usize = words
            .iter()
            .map(|word| word.text.encode_utf16().count())
            .sum();
        if total_chars == 0 {
            return 0.;
        }
        let mut passed = 0usize;
        let mut progress = 1.;
        for (index, word) in words.iter().enumerate() {
            let next_start = words
                .get(index + 1)
                .map_or(word.end_time, |next| next.start_time);
            if position < next_start {
                let chars = word.text.encode_utf16().count();
                let duration = next_start - word.start_time;
                let within = if duration > 0. {
                    ((position - word.start_time) / duration).clamp(0., 1.)
                } else {
                    1.
                };
                progress = (passed as f64 + within * chars as f64) / total_chars as f64;
                break;
            }
            passed += word.text.encode_utf16().count();
        }
        let singing_x = progress as f32 * (viewport + distance);
        return -(singing_x - viewport * 0.5).clamp(0., distance);
    }

    // SPlayer lyricScroll.ts: 30% dwell, 20% end margin (up to 2 s),
    // and a 1.2 s minimum duration for short lines.
    let start_ms = item.line_start.max(item.activated_at) * 1000.;
    let natural = ((item.line_end * 1000.) - start_ms).max(0.);
    let duration = natural.max(1200.);
    let end_margin = 2000_f64.min(duration * 0.2);
    let motion_duration = (duration - end_margin).max(1.);
    let progress = ((position * 1000. - start_ms) / motion_duration).clamp(0., 1.);
    if progress <= 0.3 {
        return 0.;
    }
    -distance * ((progress - 0.3) / 0.7).clamp(0., 1.) as f32
}

fn primary_index(lines: &[LyricLine], position: f64) -> Option<usize> {
    let index = lines
        .partition_point(|line| line.time <= position)
        .checked_sub(1)?;
    if lines[index].end_time.is_some_and(|end| position >= end) && index + 1 < lines.len() {
        Some(index + 1)
    } else {
        Some(index)
    }
}

fn line_end(lines: &[LyricLine], index: usize, duration: f64) -> f64 {
    lines[index]
        .end_time
        .or_else(|| lines.get(index + 1).map(|line| line.time))
        .unwrap_or(duration)
        .max(lines[index].time)
}

#[derive(Deserialize)]
struct FixtureLine {
    start: f64,
    end: f64,
    text: String,
    translation: String,
    words: Vec<FixtureWord>,
}

#[derive(Deserialize)]
struct FixtureWord {
    text: String,
    start: f64,
    end: f64,
}

static MOTION_FIXTURE: LazyLock<Vec<LyricLine>> = LazyLock::new(|| {
    serde_json::from_str::<Vec<FixtureLine>>(include_str!("lyric_fixture.json"))
        .expect("taskbar lyric motion fixture is valid")
        .into_iter()
        .map(|line| LyricLine {
            time: line.start,
            end_time: Some(line.end),
            text: line.text,
            translated: Some(line.translation),
            roman: None,
            words: line
                .words
                .into_iter()
                .map(|word| Word {
                    text: word.text,
                    start_time: word.start,
                    end_time: word.end,
                    roman: None,
                    ruby: None,
                })
                .collect(),
            speaker: None,
            background: vec![],
        })
        .collect()
});

#[derive(Clone, Copy)]
enum Action {
    Previous,
    Play,
    Next,
}

pub(super) struct ProbeView {
    client: Arc<Client>,
    is_light: bool,
    anchor_right: bool,
    fixture: bool,
    fixture_started: Instant,
    hovered: bool,
    previous_clicks: u64,
    play_clicks: u64,
    next_clicks: u64,
    preview_playing: bool,
    playback: Arc<Playback>,
    lyrics: Arc<Lyrics>,
    rows: Vec<AnimatedRow>,
    row_keys: Vec<(String, Role, String)>,
    layout_cache: HashMap<String, Rc<TextGeometry>>,
    active_key: Option<String>,
    activated_at: f64,
    track_identity: Option<String>,
    seek_revision: u64,
    _updates: Task<()>,
}

impl ProbeView {
    pub(super) fn new(
        client: Arc<Client>,
        is_light: bool,
        anchor_right: bool,
        fixture: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let updates = client
            .updates
            .subscribe(crate::updates::PLAYBACK | crate::updates::LYRICS);
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let snapshot = client.state.snapshot();
        Self {
            client,
            is_light,
            anchor_right,
            fixture,
            fixture_started: Instant::now(),
            hovered: false,
            previous_clicks: 0,
            play_clicks: 0,
            next_clicks: 0,
            preview_playing: false,
            playback: snapshot.playback.clone(),
            lyrics: snapshot.lyrics.clone(),
            rows: Vec::new(),
            row_keys: Vec::new(),
            layout_cache: HashMap::new(),
            active_key: None,
            activated_at: 0.,
            track_identity: None,
            seek_revision: 0,
            _updates: task,
        }
    }

    pub(super) fn snapshot(&self) -> Value {
        json!({
            "hovered": self.hovered,
            "fixture": self.fixture,
            "fixture_position_secs": self.fixture.then(|| self.fixture_position()),
            "current_line": self.active_key,
            "previous_clicks": self.previous_clicks,
            "play_clicks": self.play_clicks,
            "next_clicks": self.next_clicks,
            "preview_playing": self.preview_playing,
            "rows": self.row_keys.iter().map(|(key, role, text)| json!({
                "key": key,
                "role": match role { Role::Primary => "primary", Role::Secondary => "secondary" },
                "text": text,
            })).collect::<Vec<_>>(),
        })
    }

    fn fixture_position(&self) -> f64 {
        let duration = MOTION_FIXTURE
            .last()
            .map_or(1., |line| line.end_time.unwrap_or(1.));
        self.fixture_started.elapsed().as_secs_f64() % duration.max(0.001)
    }

    fn button(
        &self,
        id: &'static str,
        glyph: Icon,
        action: Action,
        edge: f32,
        ink: u32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Button::new(id)
            .size(px(edge))
            .flex_shrink_0()
            .rounded(px(6.))
            .p_0()
            .border_1()
            .border_color(tint(ink, 0.24))
            .bg(transparent_black())
            .shadow_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |el| el.bg(tint(ink, 0.16)))
            .active(move |el| el.bg(tint(ink, 0.16)))
            .child(svg().path(glyph.path()).size(px(14.)).text_color(rgb(ink)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                match action {
                    Action::Previous => this.previous_clicks += 1,
                    Action::Play => {
                        this.play_clicks += 1;
                        this.preview_playing = !this.preview_playing;
                    }
                    Action::Next => this.next_clicks += 1,
                }
                cx.notify();
            }))
    }

    fn content(&mut self, frame: ContentFrame<'_>) -> Vec<DisplayItem> {
        let ContentFrame {
            position,
            duration,
            title,
            artist,
            lines,
            matched,
            track_identity,
            seek_revision,
        } = frame;
        let Some(index) = matched.then(|| primary_index(lines, position)).flatten() else {
            let title = if title.is_empty() {
                "SPlayer Next"
            } else {
                title
            };
            let artist = if artist.is_empty() {
                crate::tr!("desktop_lyrics.unknown_artist")
            } else {
                artist
            };
            return vec![
                DisplayItem {
                    key: "meta-title".into(),
                    text: title.into(),
                    role: Role::Primary,
                    line_start: 0.,
                    line_end: duration,
                    activated_at: position,
                    highlight_words: vec![],
                    timing_words: vec![],
                },
                DisplayItem {
                    key: "meta-artist".into(),
                    text: artist.into(),
                    role: Role::Secondary,
                    line_start: 0.,
                    line_end: duration,
                    activated_at: position,
                    highlight_words: vec![],
                    timing_words: vec![],
                },
            ];
        };

        let current_key = format!("line-{index}");
        let line = &lines[index];
        if self.active_key.as_deref() != Some(&current_key)
            || self.track_identity != track_identity
            || self.seek_revision != seek_revision
        {
            self.active_key = Some(current_key);
            self.track_identity = track_identity;
            self.seek_revision = seek_revision;
            self.activated_at = position.max(line.time);
        }
        let mut result = Vec::with_capacity(2);
        let end = line_end(lines, index, duration);
        result.push(DisplayItem {
            key: format!("line-{index}"),
            text: line.text.clone(),
            role: Role::Primary,
            line_start: line.time,
            line_end: end,
            activated_at: self.activated_at,
            highlight_words: line.words.clone(),
            timing_words: line.words.clone(),
        });
        if let Some(translation) = line.translated.as_deref().filter(|text| !text.is_empty()) {
            result.push(DisplayItem {
                key: format!("translation-{index}"),
                text: translation.to_owned(),
                role: Role::Secondary,
                line_start: line.time,
                line_end: end,
                activated_at: self.activated_at,
                highlight_words: vec![],
                timing_words: line.words.clone(),
            });
        } else if let Some(next) = lines.get(index + 1) {
            let next_end = line_end(lines, index + 1, duration);
            result.push(DisplayItem {
                key: format!("line-{}", index + 1),
                text: next.text.clone(),
                role: Role::Secondary,
                line_start: next.time,
                line_end: next_end,
                activated_at: position.max(next.time),
                highlight_words: next.words.clone(),
                timing_words: next.words.clone(),
            });
        }
        result
    }

    fn layout(&mut self, item: &DisplayItem, window: &Window) -> Rc<TextGeometry> {
        let mut key = item.text.clone();
        key.push('\0');
        for word in &item.highlight_words {
            key.push_str(&word.text);
            key.push('\u{1f}');
        }
        if !self.layout_cache.contains_key(&key) && self.layout_cache.len() >= 16 {
            self.layout_cache.clear();
        }
        self.layout_cache
            .entry(key)
            .or_insert_with(|| {
                Rc::new(TextGeometry::new(&item.text, &item.highlight_words, window))
            })
            .clone()
    }

    fn sample(row: &AnimatedRow, now: Instant) -> Pose {
        let progress = (now.saturating_duration_since(row.started).as_secs_f32()
            / LINE_MOTION.as_secs_f32())
        .clamp(0., 1.);
        let eased = Easing::CubicBezier {
            x1: 0.4,
            y1: 0.,
            x2: 0.2,
            y2: 1.,
        }
        .sample(progress);
        Pose {
            top: row.from.top + (row.target.top - row.from.top) * eased,
            scale: row.from.scale + (row.target.scale - row.from.scale) * eased,
            opacity: row.from.opacity + (row.target.opacity - row.from.opacity) * eased,
        }
    }

    fn retarget(&mut self, desired: Vec<DisplayItem>, window: &Window, now: Instant) {
        let signature: Vec<_> = desired
            .iter()
            .map(|item| (item.key.clone(), item.role, item.text.clone()))
            .collect();
        if signature == self.row_keys {
            return;
        }
        let first = self.row_keys.is_empty();
        let mut old = std::mem::take(&mut self.rows);
        let mut next = Vec::with_capacity(4);
        for (index, item) in desired.into_iter().enumerate() {
            let target = Pose {
                top: ROW_TOPS[index.min(1)],
                scale: item.font_scale(),
                opacity: 1.,
            };
            let retained = old
                .iter()
                .position(|row| !row.exiting && row.item.key == item.key)
                .map(|index| old.remove(index));
            let geometry = self.layout(&item, window);
            let from = if first {
                target
            } else if let Some(row) = &retained {
                Self::sample(row, now)
            } else {
                Pose {
                    top: target.top + LINE_HEIGHT,
                    opacity: 0.,
                    ..target
                }
            };
            next.push(AnimatedRow {
                item,
                geometry,
                from,
                target,
                started: now,
                exiting: false,
            });
        }
        if !first {
            for row in old.into_iter().filter(|row| !row.exiting).take(2) {
                let from = Self::sample(&row, now);
                next.push(AnimatedRow {
                    item: row.item,
                    geometry: row.geometry,
                    from,
                    target: Pose {
                        top: from.top - LINE_HEIGHT * from.scale,
                        opacity: 0.,
                        ..from
                    },
                    started: now,
                    exiting: true,
                });
            }
        }
        self.rows = next;
        self.row_keys = signature;
    }
}

impl Render for ProbeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let snapshot = self.client.state.snapshot();
        self.playback = snapshot.playback.clone();
        self.lyrics = snapshot.lyrics.clone();

        let (position, duration, playing, title, artist, track_identity, seek_revision) =
            if self.fixture {
                let duration = MOTION_FIXTURE
                    .last()
                    .map_or(10., |line| line.end_time.unwrap_or(10.));
                (
                    self.fixture_position(),
                    duration,
                    true,
                    "Release My Soul · Static Preview".to_owned(),
                    "Aimee Blackschleger".to_owned(),
                    Some("taskbar-motion-fixture".to_owned()),
                    0,
                )
            } else {
                (
                    self.playback.at(now),
                    self.playback.duration,
                    self.playback.playing,
                    self.playback.title.clone(),
                    self.playback.artist.clone(),
                    self.playback.file_path.clone(),
                    self.playback.seek_revision,
                )
            };
        let live_lines = self.lyrics.lines.clone();
        let live_matched = self.lyrics.track == self.playback.file_path;
        let lines: &[LyricLine] = if self.fixture {
            &MOTION_FIXTURE
        } else if live_matched {
            live_lines.as_slice()
        } else {
            &[]
        };
        let matched = self.fixture || !lines.is_empty();
        let desired = self.content(ContentFrame {
            position,
            duration,
            title: &title,
            artist: &artist,
            lines,
            matched,
            track_identity,
            seek_revision,
        });
        self.retarget(desired, window, now);

        let height = f32::from(window.viewport_size().height).max(1.);
        let inset = ((height - PRIMARY_SIZE * 1.4 * 1.82) / 2.).clamp(1., 4.);
        let content_height = (height - inset * 2.).max(1.);
        let font_size = PRIMARY_SIZE.min(content_height / (1.4 * 1.82));
        let lyric_opacity = motion::transition(
            "taskbar-lyric-line-fade",
            if self.hovered { 0. } else { 1. },
            crate::controls::ease(180),
            window,
            cx,
        );
        let song_info_opacity = motion::transition(
            "taskbar-lyric-song-info-opacity",
            if self.hovered { 1. } else { 0. },
            crate::controls::ease(180).delay(if self.hovered {
                Duration::from_millis(80)
            } else {
                Duration::ZERO
            }),
            window,
            cx,
        );
        let controls_width = motion::transition(
            "taskbar-lyric-controls-width",
            if self.hovered {
                (content_height - 8.).max(1.) * 3. + 16.
            } else {
                0.
            },
            Transition::new(Duration::from_millis(450)).easing(Easing::CubicBezier {
                x1: 0.22,
                y1: 1.,
                x2: 0.36,
                y2: 1.,
            }),
            window,
            cx,
        );
        let ink = if self.is_light {
            0x1a1a1a
        } else {
            tokens::WHITE
        };
        let secondary = tint(
            if self.is_light {
                tokens::BLACK
            } else {
                tokens::WHITE
            },
            if self.is_light { 0.62 } else { 0.5 },
        );
        let cover = div()
            .size(px(content_height))
            .flex_shrink_0()
            .p(px(4.))
            .child(
                img("song.jpg")
                    .size_full()
                    .rounded(px(6.))
                    .object_fit(ObjectFit::Cover),
            );

        let area_width = (f32::from(window.viewport_size().width)
            - 12.
            - content_height
            - 8.
            - if controls_width > 0. {
                controls_width
            } else {
                0.
            })
        .max(0.);
        let mut lyric_layer = div().absolute().inset_0().opacity(lyric_opacity);
        let mut needs_frame = self.fixture;
        for row in &self.rows {
            let pose = Self::sample(row, now);
            let completed = now.saturating_duration_since(row.started) >= LINE_MOTION;
            needs_frame |= !completed;
            if completed && row.exiting {
                continue;
            }
            let font_scale = pose.scale * font_size / PRIMARY_SIZE;
            let text_width = row.geometry.width * font_scale;
            let overflow = (text_width - area_width).max(0.);
            let offset = if row.exiting {
                0.
            } else {
                horizontal_offset(&row.item, position, overflow, area_width)
            };
            let karaoke = row.item.is_word_timed()
                && !row.item.key.starts_with("translation-")
                && !row.exiting;
            if playing && (overflow > 0.5 || karaoke) {
                needs_frame = true;
            }
            let left = if overflow > 0.5 {
                offset
            } else if self.anchor_right {
                area_width - text_width
            } else {
                0.
            };
            let geometry = row.geometry.clone();
            let line_start = row.item.line_start;
            let text_position = position;
            let is_light = self.is_light;
            let plain_ink = if row.item.role == Role::Primary {
                rgb(ink).into()
            } else {
                tint(
                    if is_light {
                        tokens::BLACK
                    } else {
                        tokens::WHITE
                    },
                    if is_light { 0.62 } else { 0.5 },
                )
            };
            lyric_layer = lyric_layer.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        geometry.paint(
                            TextPaint {
                                origin: bounds.origin,
                                scale: font_scale,
                                line_start,
                                position: text_position,
                                karaoke,
                                is_light,
                                plain_ink,
                            },
                            window,
                        );
                    },
                )
                .absolute()
                .left(px(left))
                .top(px(pose.top))
                .w(px(text_width.max(1.)))
                .h(px((row.geometry.height * font_scale).max(1.)))
                .opacity(pose.opacity),
            );
        }
        if needs_frame {
            window.request_animation_frame();
        }

        let title = if title.is_empty() {
            "SPlayer Next"
        } else {
            title.as_str()
        };
        let artist = if artist.is_empty() {
            crate::tr!("desktop_lyrics.unknown_artist")
        } else {
            artist.as_str()
        };
        let mut song_info = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .justify_evenly()
            .overflow_hidden()
            .when(self.anchor_right, |element| element.items_end())
            .opacity(song_info_opacity);
        for (index, text) in [title, artist].into_iter().enumerate() {
            let size = if index == 0 {
                font_size
            } else {
                font_size * SECONDARY_SIZE / PRIMARY_SIZE
            };
            let color = if index == 0 {
                rgb(ink).into()
            } else {
                secondary
            };
            song_info = song_info.child(
                div()
                    .w_full()
                    .h(px(size * 1.4))
                    .text_size(px(size))
                    .line_height(px(size * 1.4))
                    .truncate()
                    .text_color(color)
                    .child(crate::typography::label(text)),
            );
        }
        let text = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .mx(px(4.))
            .relative()
            .overflow_hidden()
            .child(lyric_layer)
            .child(song_info);

        let controls = (controls_width > 0.).then(|| {
            let edge = (content_height - 8.).max(1.);
            div()
                .flex_shrink_0()
                .w(px(controls_width))
                .h_full()
                .p(px(4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .overflow_hidden()
                .opacity(motion::transition(
                    "taskbar-lyric-controls-opacity",
                    if self.hovered { 1. } else { 0. },
                    Transition::new(Duration::from_millis(250)).delay(if self.hovered {
                        Duration::from_millis(100)
                    } else {
                        Duration::ZERO
                    }),
                    window,
                    cx,
                ))
                .when(self.hovered, |element| {
                    element.child(self.button(
                        "taskbar-probe-previous",
                        Icon::SkipBack,
                        Action::Previous,
                        edge,
                        ink,
                        cx,
                    ))
                })
                .when(self.hovered, |element| {
                    element.child(self.button(
                        "taskbar-probe-play",
                        if self.preview_playing {
                            Icon::Pause
                        } else {
                            Icon::Play
                        },
                        Action::Play,
                        edge,
                        ink,
                        cx,
                    ))
                })
                .when(self.hovered, |element| {
                    element.child(self.button(
                        "taskbar-probe-next",
                        Icon::SkipForward,
                        Action::Next,
                        edge,
                        ink,
                        cx,
                    ))
                })
        });
        let mut content = div()
            .w_full()
            .h(px(content_height))
            .rounded(px(8.))
            .overflow_hidden()
            .flex()
            .items_center()
            .when(self.anchor_right, |element| element.flex_row_reverse())
            .child(cover);
        if let Some(controls) = controls {
            content = content.child(controls);
        }
        content = content.child(text);

        div()
            .id("taskbar-lyric-probe-root")
            .size_full()
            .px(px(6.))
            .flex()
            .items_center()
            .overflow_hidden()
            .font_family("Segoe UI")
            .font_weight(FontWeight::NORMAL)
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if this.hovered != *hovered {
                    this.hovered = *hovered;
                    cx.notify();
                }
            }))
            .child(content)
    }
}
