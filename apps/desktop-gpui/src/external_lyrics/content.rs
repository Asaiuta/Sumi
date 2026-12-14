//! The overlay projects the shared lyric snapshot without changing service data.
use crate::{
    lyric_content::{LyricLine, Word},
    preferences::{DesktopAlignment, DesktopLyric, LyricAlignment},
    service_adapter::{Lyrics, state::Playback},
};
use std::{rc::Rc, sync::Arc};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Key {
    Title,
    Artist,
    EmptySecondary,
    Line(usize),
    Translation(usize),
}

#[derive(Clone)]
pub(crate) struct Item {
    pub key: Key,
    pub line: Rc<LyricLine>,
    pub next: bool,
    pub placeholder: bool,
    pub alignment: LyricAlignment,
}

impl Item {
    pub(crate) fn same_line(&self, other: &Self) -> bool {
        self.key == other.key && Rc::ptr_eq(&self.line, &other.line)
    }
    pub(crate) fn same_presentation(&self, other: &Self) -> bool {
        self.same_line(other) && self.next == other.next && self.alignment == other.alignment
    }
    pub(crate) fn timed_with(&self, word_by_word: bool, auto_timing: bool) -> bool {
        word_by_word && !self.placeholder && (auto_timing || self.line.words.len() > 1)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ProjectionOptions {
    pub translation: bool,
    pub double_line: bool,
    pub alignment: DesktopAlignment,
    pub auto_timing: bool,
    pub placeholder_title: String,
    pub fallback_artist: bool,
    pub keep_empty_secondary: bool,
}
impl From<&DesktopLyric> for ProjectionOptions {
    fn from(style: &DesktopLyric) -> Self {
        Self {
            translation: style.translation,
            double_line: style.double_line,
            alignment: style.alignment,
            auto_timing: style.auto_timing,
            placeholder_title: super::DESKTOP_PLACEHOLDER_TITLE.to_owned(),
            fallback_artist: true,
            keep_empty_secondary: false,
        }
    }
}

/// Own only the current/next projection. Ordinary frames borrow it unchanged;
/// promotion shares the previous next line with its existing shaped geometry.
#[derive(Default)]
pub(crate) struct Projection {
    source: Arc<Vec<LyricLine>>,
    track: Option<String>,
    matched: bool,
    title: String,
    artist: String,
    duration: f64,
    layout: Option<ProjectionOptions>,
    index: Option<usize>,
    items: Vec<Item>,
}
impl Projection {
    pub fn sync(
        &mut self,
        playback: &Playback,
        lyrics: &Lyrics,
        position: f64,
        style: &DesktopLyric,
    ) -> &[Item] {
        self.sync_with_options(playback, lyrics, position, ProjectionOptions::from(style))
    }

    pub(crate) fn sync_with_options(
        &mut self,
        playback: &Playback,
        lyrics: &Lyrics,
        position: f64,
        options: ProjectionOptions,
    ) -> &[Item] {
        let matched = lyrics.track == playback.file_path;
        let lines = if matched {
            lyrics.lines.as_slice()
        } else {
            &[]
        };
        let index = primary_index(lines, position);
        let layout = options.clone();
        let replaced = !Arc::ptr_eq(&self.source, &lyrics.lines)
            || self.track != playback.file_path
            || self.matched != matched
            || self.title != playback.title
            || self.artist != playback.artist
            || self.duration != playback.duration
            || self.layout.as_ref() != Some(&layout);
        if replaced || self.index != index {
            let previous = if replaced {
                &[][..]
            } else {
                self.items.as_slice()
            };
            self.items = items(playback, lines, index, options, previous);
            self.index = index;
            if replaced {
                self.source = lyrics.lines.clone();
                self.track.clone_from(&playback.file_path);
                self.matched = matched;
                self.title.clone_from(&playback.title);
                self.artist.clone_from(&playback.artist);
                self.duration = playback.duration;
                self.layout = Some(layout);
            }
        }
        &self.items
    }
    pub(crate) fn next_change(&self, position: f64) -> Option<f64> {
        let index = self.index?;
        let next = self.source.get(index + 1)?;
        [self.source[index].end_time, Some(next.time)]
            .into_iter()
            .flatten()
            .filter(|time| time.is_finite() && *time > position)
            .min_by(f64::total_cmp)
    }
}

fn placeholder(key: Key, text: &str, next: bool, alignment: LyricAlignment) -> Item {
    Item {
        key,
        line: Rc::new(LyricLine {
            time: 0.,
            end_time: None,
            text: text.into(),
            translated: None,
            roman: None,
            words: vec![],
            speaker: None,
            background: vec![],
        }),
        next,
        placeholder: true,
        alignment,
    }
}

fn items(
    playback: &Playback,
    lines: &[LyricLine],
    index: Option<usize>,
    options: ProjectionOptions,
    previous: &[Item],
) -> Vec<Item> {
    let Some(index) = index else {
        // Untimed song information has no lyric row to alternate against.
        // Retain the explicit alignment, including the previous right fallback.
        let alignment = match options.alignment {
            DesktopAlignment::Left => LyricAlignment::Left,
            DesktopAlignment::Center => LyricAlignment::Center,
            DesktopAlignment::Right | DesktopAlignment::Alternating => LyricAlignment::Right,
        };
        let title = if playback.title.is_empty() {
            options.placeholder_title.as_str()
        } else {
            &playback.title
        };
        let mut items = vec![placeholder(Key::Title, title, false, alignment)];
        if options.double_line && (!playback.title.is_empty() || options.keep_empty_secondary) {
            items.push(placeholder(
                Key::Artist,
                if !options.fallback_artist {
                    ""
                } else if playback.artist.is_empty() {
                    crate::tr!("desktop_lyrics.unknown_artist")
                } else {
                    &playback.artist
                },
                true,
                alignment,
            ));
        }
        return items;
    };
    let align = |i: usize| match options.alignment {
        DesktopAlignment::Alternating => match lines[i].speaker {
            Some(0) => LyricAlignment::Left,
            Some(1) => LyricAlignment::Right,
            _ => options.alignment.for_line(i),
        },
        explicit => explicit.for_line(i),
    };
    let item = |i: usize, next| {
        if let Some(old) = previous.iter().find(|item| item.key == Key::Line(i)) {
            return Item {
                next,
                alignment: align(i),
                ..old.clone()
            };
        }
        let mut line = lines[i].clone();
        line.end_time = Some(
            line.end_time
                .or_else(|| lines.get(i + 1).map(|l| l.time))
                .unwrap_or(playback.duration)
                .max(line.time),
        );
        if options.auto_timing
            && let Some(word) = crate::lyric_content::estimated_word(&line, playback.duration)
        {
            line.words.push(word);
        }
        Item {
            key: Key::Line(i),
            line: Rc::new(line),
            next,
            placeholder: false,
            alignment: align(i),
        }
    };
    let mut result = vec![item(index, false)];
    if options.translation
        && let Some(text) = lines[index].translated.as_deref().filter(|t| !t.is_empty())
    {
        result.push(placeholder(
            Key::Translation(index),
            text,
            true,
            align(index),
        ));
    } else if options.double_line {
        if index + 1 < lines.len() {
            result.push(item(index + 1, true));
        } else if options.keep_empty_secondary {
            result.push(placeholder(Key::EmptySecondary, "", true, align(index)));
        }
    }
    result
}

fn primary_index(lines: &[LyricLine], position: f64) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let index = lines
        .partition_point(|line| line.time <= position)
        .saturating_sub(1);
    if lines[index].end_time.is_some_and(|end| position >= end) && index + 1 < lines.len() {
        Some(index + 1)
    } else {
        Some(index)
    }
}

#[cfg(test)]
fn sweep(word: &Word, line_start: f64, position: f64) -> f32 {
    let range = sweep_range(word, line_start);
    ((position - range.start) / (range.end - range.start)).clamp(0., 1.) as f32
}

pub(super) fn sweep_range(word: &Word, line_start: f64) -> std::ops::Range<f64> {
    let start = line_start
        .max(word.start_time - 0.08_f64.min((word.end_time - word.start_time).abs() * 0.3));
    start..start + (word.end_time - start).max(0.001)
}

pub(crate) fn scroll_progress(position: f64, activated: f64, start: f64, end: f64) -> f32 {
    let range = scroll_range(activated, start, end);
    ((position - range.start) / (range.end - range.start)).clamp(0., 1.) as f32
}

pub(crate) fn scroll_range(activated: f64, start: f64, end: f64) -> std::ops::Range<f64> {
    let start = activated.max(start);
    let duration = (end - start).max(1.2);
    let motion = (duration - 2_f64.min(duration * 0.2)).max(0.001);
    start + motion * 0.3..start + motion
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(time: f64, text: &str, translation: Option<&str>) -> LyricLine {
        LyricLine {
            time,
            text: text.into(),
            translated: translation.map(str::to_owned),
            end_time: None,
            roman: None,
            words: vec![],
            speaker: None,
            background: vec![],
        }
    }
    #[test]
    fn review_regression_missing_lyrics_preserve_explicit_alignment() {
        let playback = Playback {
            file_path: Some("current.wav".into()),
            title: "Title".into(),
            artist: "Artist".into(),
            ..Playback::default()
        };
        for (alignment, expected) in [
            (DesktopAlignment::Left, LyricAlignment::Left),
            (DesktopAlignment::Center, LyricAlignment::Center),
            (DesktopAlignment::Right, LyricAlignment::Right),
        ] {
            let style = DesktopLyric {
                alignment,
                ..DesktopLyric::default()
            };
            for lyrics in [
                Lyrics::default(),
                Lyrics {
                    track: Some("previous.wav".into()),
                    lines: Arc::new(vec![line(0., "previous lyrics", None)]),
                    ..Lyrics::default()
                },
            ] {
                let mut projection = Projection::default();
                let shown = projection.sync(&playback, &lyrics, 0., &style);
                assert_eq!(shown.len(), 2);
                assert!(matches!(shown[0].key, Key::Title));
                assert_eq!(shown[0].line.text, "Title");
                assert!(matches!(shown[1].key, Key::Artist));
                assert_eq!(shown[1].line.text, "Artist");
                assert!(shown.iter().all(|item| item.alignment == expected));
            }
        }
    }

    #[test]
    fn alternating_desktop_alignment_prefers_ttml_agent_order() {
        let playback = Playback {
            duration: 10.,
            ..Playback::default()
        };
        let mut first = line(1., "first", None);
        first.speaker = Some(0);
        let mut second = line(2., "second", None);
        second.speaker = Some(1);
        let lines = [first, second];
        let style = DesktopLyric {
            alignment: DesktopAlignment::Alternating,
            ..DesktopLyric::default()
        };
        let rows = items(
            &playback,
            &lines,
            Some(0),
            ProjectionOptions::from(&style),
            &[],
        );
        assert_eq!(rows[0].alignment, LyricAlignment::Left);
        assert_eq!(rows[1].alignment, LyricAlignment::Right);
    }

    #[test]
    fn translation_takes_precedence_even_with_double_line_disabled() {
        let playback = Playback {
            title: "Track".into(),
            artist: "Artist".into(),
            duration: 20.,
            ..Playback::default()
        };
        let lyrics = Lyrics {
            lines: Arc::new(vec![
                line(2., "first", Some("translation")),
                line(7., "second", None),
            ]),
            ..Lyrics::default()
        };
        let mut projection = Projection::default();
        let mut style = DesktopLyric {
            double_line: false,
            ..DesktopLyric::default()
        };
        assert_eq!(
            projection
                .sync(&playback, &Lyrics::default(), 1., &style)
                .len(),
            1
        );
        assert!(matches!(
            projection.sync(&playback, &lyrics, 1., &style)[0].key,
            Key::Line(0)
        ));
        let shown = projection.sync(&playback, &lyrics, 3., &style);
        assert_eq!(shown.len(), 2);
        assert!(shown[1].placeholder);
        assert_eq!(shown[0].line.words[0].end_time, 7.);
        style.translation = false;
        style.double_line = true;
        let shown = projection.sync(&playback, &lyrics, 3., &style);
        assert!(matches!(shown[1].key, Key::Line(1)));
        assert!(shown[1].next);
        assert!(lyrics.lines[0].words.is_empty());
    }

    #[test]
    fn island_double_line_keeps_blank_secondary_for_last_line_and_missing_title() {
        let options = ProjectionOptions {
            translation: true,
            double_line: true,
            alignment: DesktopAlignment::Center,
            auto_timing: false,
            placeholder_title: "Sumi".into(),
            fallback_artist: false,
            keep_empty_secondary: true,
        };
        let playback = Playback {
            file_path: Some("one-line.wav".into()),
            title: "One line".into(),
            duration: 10.,
            ..Playback::default()
        };
        let lyrics = Lyrics {
            track: Some("one-line.wav".into()),
            lines: Arc::new(vec![line(0., "last lyric", None)]),
            ..Lyrics::default()
        };
        let mut projection = Projection::default();
        let shown = projection.sync_with_options(&playback, &lyrics, 1., options.clone());
        assert_eq!(shown.len(), 2);
        assert!(matches!(shown[1].key, Key::EmptySecondary));
        assert!(shown[1].placeholder);
        assert!(shown[1].line.text.is_empty());

        let playback = Playback::default();
        let shown =
            projection.sync_with_options(&playback, &Lyrics::default(), 0., options.clone());
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].line.text, "Sumi");
        assert!(shown[1].line.text.is_empty());

        let playback = Playback {
            title: "No lyrics".into(),
            artist: "Singer".into(),
            ..Playback::default()
        };
        let artist_options = ProjectionOptions {
            fallback_artist: true,
            ..options.clone()
        };
        let shown = projection.sync_with_options(&playback, &Lyrics::default(), 0., artist_options);
        assert_eq!(shown[0].line.text, "No lyrics");
        assert_eq!(shown[1].line.text, "Singer");

        let mut single_line = options;
        single_line.double_line = false;
        let shown = projection.sync_with_options(&playback, &Lyrics::default(), 0., single_line);
        assert_eq!(shown.len(), 1);
    }

    #[test]
    fn projection_reuses_rows_and_promotes_next_without_copying_words() {
        let playback = Playback {
            duration: 30.,
            ..Playback::default()
        };
        let mut lyrics = Lyrics {
            lines: Arc::new(vec![
                line(0., "first", None),
                line(10., "second", None),
                line(20., "third", None),
            ]),
            ..Lyrics::default()
        };
        let mut style = DesktopLyric::default();
        let mut projection = Projection::default();
        let first = projection.sync(&playback, &lyrics, 1., &style)[0]
            .line
            .clone();
        let second = projection.items[1].line.clone();
        let rows = projection.items.as_ptr();
        for position in [2., 3., 4., 9.] {
            let items = projection.sync(&playback, &lyrics, position, &style);
            assert_eq!(items.as_ptr(), rows);
            assert!(Rc::ptr_eq(&first, &items[0].line));
        }
        // Paint-only preferences do not invalidate content or shaped geometry.
        style.played = 0xff0000;
        style.word_by_word = false;
        assert!(Rc::ptr_eq(
            &first,
            &projection.sync(&playback, &lyrics, 9., &style)[0].line
        ));
        let items = projection.sync(&playback, &lyrics, 10., &style);
        assert!(Rc::ptr_eq(&second, &items[0].line));
        assert!(!items[0].next);
        assert_eq!(items[1].line.text, "third");
        assert_eq!(projection.next_change(10.), Some(20.));
        assert_eq!(
            projection.sync(&playback, &lyrics, 1., &style)[0].line.text,
            "first"
        );
        // New snapshots cannot reuse an old row just because the index is equal.
        Arc::make_mut(&mut lyrics.lines)[0].text = "replacement".into();
        assert_eq!(
            projection.sync(&playback, &lyrics, 1., &style)[0].line.text,
            "replacement"
        );
        style.auto_timing = false;
        assert!(
            projection.sync(&playback, &lyrics, 1., &style)[0]
                .line
                .words
                .is_empty()
        );
    }
    #[test]
    fn quiet_line_boundaries_and_track_mismatch_do_not_leave_stale_lyrics() {
        let mut playback = Playback {
            file_path: Some("a".into()),
            title: "Title A".into(),
            duration: 30.,
            ..Playback::default()
        };
        let mut first = line(2., "first", None);
        first.end_time = Some(5.);
        let lyrics = Lyrics {
            track: Some("a".into()),
            lines: Arc::new(vec![
                first,
                line(10., "second", None),
                line(20., "third", None),
            ]),
            ..Lyrics::default()
        };
        let style = DesktopLyric {
            word_by_word: false,
            ..DesktopLyric::default()
        };
        let mut projection = Projection::default();
        projection.sync(&playback, &lyrics, 0., &style);
        assert_eq!(projection.next_change(0.), Some(5.));
        assert_eq!(
            projection.sync(&playback, &lyrics, 5., &style)[0].line.text,
            "second"
        );
        assert_eq!(projection.next_change(5.), Some(20.));
        projection.sync(&playback, &lyrics, 20., &style);
        assert_eq!(projection.next_change(20.), None);
        playback.file_path = Some("b".into());
        playback.title = "Title B".into();
        assert_eq!(
            projection.sync(&playback, &lyrics, 0., &style)[0].line.text,
            "Title B"
        );
        assert_eq!(projection.next_change(0.), None);
    }
    #[test]
    fn word_preroll_and_long_line_holds_match_reference() {
        let word = Word {
            text: "a".into(),
            start_time: 2.,
            end_time: 3.,
            roman: None,
            ruby: None,
        };
        assert_eq!(sweep(&word, 2., 1.99), 0.);
        assert!((sweep(&word, 0., 2.) - 0.08 / 1.08).abs() < 0.0001);
        assert_eq!(scroll_progress(2.4, 0., 0., 10.), 0.);
        assert_eq!(scroll_progress(8., 0., 0., 10.), 1.);
        assert_eq!(scroll_progress(7., 7., 0., 10.), 0.);
    }
    #[test]
    fn long_line_hold_has_one_deadline_and_a_bounded_animation() {
        let range = scroll_range(0., 0., 10.);
        assert_eq!(
            crate::lyric_timing::Wake::during(range.clone(), 0.),
            crate::lyric_timing::Wake::At(2.4)
        );
        assert_eq!(
            crate::lyric_timing::Wake::during(range.clone(), 2.4),
            crate::lyric_timing::Wake::Frame
        );
        assert_eq!(
            crate::lyric_timing::Wake::during(range, 8.),
            crate::lyric_timing::Wake::Idle
        );
        let range = scroll_range(7., 0., 10.);
        assert_eq!(
            crate::lyric_timing::Wake::during(range.clone(), 7.),
            crate::lyric_timing::Wake::At(range.start)
        );
        assert_eq!(
            crate::lyric_timing::Wake::during(range.clone(), range.start),
            crate::lyric_timing::Wake::Frame
        );
        assert_eq!(
            crate::lyric_timing::Wake::during(range.clone(), range.end),
            crate::lyric_timing::Wake::Idle
        );
    }
}
