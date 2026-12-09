//! Shared lyric timeline data and display-only normalization. Service data stays
//! unchanged; segmentation runs once when a lyric snapshot is published.

pub type Word = sumi_application::application::lyrics::LyricWord;
pub(crate) use exclusion::Filter;
mod exclusion;

#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct LyricLine {
    pub time: f64,
    pub end_time: Option<f64>,
    pub text: String,
    pub translated: Option<String>,
    pub roman: Option<String>,
    pub words: Vec<Word>,
    pub speaker: Option<u8>,
    pub background: Vec<sumi_application::application::lyrics::LyricSubline>,
}

pub fn active_line(lines: &[LyricLine], position: f64) -> Option<usize> {
    lines
        .partition_point(|line| line.time <= position)
        .checked_sub(1)
}

pub fn validate_lyrics(lines: &[LyricLine]) -> bool {
    let mut previous = -1.;
    for line in lines {
        if line.speaker.is_some_and(|speaker| {
            speaker >= sumi_application::application::lyrics::MAX_LYRIC_AGENTS
        }) {
            return false;
        }
        if !line.time.is_finite() || line.time < previous || line.time < 0. {
            return false;
        }
        if line
            .end_time
            .is_some_and(|end| !end.is_finite() || end < line.time)
        {
            return false;
        }
        previous = line.time;
        let mut word_start = line.time;
        for word in &line.words {
            if !word.start_time.is_finite()
                || !word.end_time.is_finite()
                || word.start_time < word_start
                || word.end_time < word.start_time
            {
                return false;
            }
            word_start = word.start_time;
        }
        for subline in &line.background {
            if subline.speaker.is_some_and(|speaker| {
                speaker >= sumi_application::application::lyrics::MAX_LYRIC_AGENTS
            }) {
                return false;
            }
            if !subline.time.is_finite()
                || subline.time < 0.
                || subline
                    .end_time
                    .is_some_and(|end| !end.is_finite() || end < subline.time)
            {
                return false;
            }
            let mut previous = subline.time;
            for word in subline.words.iter().flatten() {
                if !word.start_time.is_finite()
                    || !word.end_time.is_finite()
                    || word.start_time < previous
                    || word.end_time < word.start_time
                {
                    return false;
                }
                previous = word.start_time;
            }
        }
    }
    true
}

/// The renderer and its measured row geometry consume the same secondary rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecondaryKind {
    Translation,
    Romanization,
    Background,
}

pub fn alignment(
    line: &LyricLine,
    preference: crate::preferences::LyricAlignment,
) -> crate::preferences::LyricAlignment {
    alignment_for_speaker(line.speaker, preference)
}

pub fn alignment_for_speaker(
    speaker: Option<u8>,
    preference: crate::preferences::LyricAlignment,
) -> crate::preferences::LyricAlignment {
    use crate::preferences::LyricAlignment;
    match preference {
        LyricAlignment::Auto => match speaker {
            Some(1) => LyricAlignment::Right,
            _ => LyricAlignment::Left,
        },
        explicit => explicit,
    }
}

pub fn secondary_lines(
    line: &LyricLine,
    translation: bool,
    romanization: bool,
) -> impl Iterator<Item = (SecondaryKind, &str)> {
    auxiliary_lines(line, translation, romanization).chain(
        line.background
            .iter()
            .filter(|subline| !subline.text.is_empty())
            .map(|subline| (SecondaryKind::Background, subline.text.as_str())),
    )
}

pub fn auxiliary_lines(
    line: &LyricLine,
    translation: bool,
    romanization: bool,
) -> impl Iterator<Item = (SecondaryKind, &str)> {
    [
        (
            SecondaryKind::Translation,
            translation,
            line.translated.as_deref(),
        ),
        (
            SecondaryKind::Romanization,
            romanization,
            line.roman.as_deref(),
        ),
    ]
    .into_iter()
    .filter_map(|(kind, visible, text)| {
        text.filter(|text| visible && !text.is_empty())
            .map(|text| (kind, text))
    })
}

fn cjk(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff |
        0xf900..=0xfaff | 0x20000..=0x323af)
}

fn collapsed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn prepare(lines: Vec<LyricLine>) -> Vec<LyricLine> {
    lines
        .into_iter()
        .map(|mut line| {
            line.translated = line.translated.as_deref().map(collapsed);
            line.roman = line.roman.as_deref().map(collapsed);
            for subline in &mut line.background {
                subline.text = collapsed(&subline.text);
            }
            if line.words.is_empty() {
                line.text = collapsed(&line.text);
                return line;
            }
            line.words = line.words.iter().flat_map(split).collect();
            line.text = line.words.iter().map(|word| word.text.as_str()).collect();
            line
        })
        .collect()
}

/// Supply a line-wide sweep only when the provider supplied no word timing.
pub fn estimated_word(line: &LyricLine, fallback_end: f64) -> Option<Word> {
    let end = line.end_time.unwrap_or(fallback_end);
    (line.words.is_empty() && !line.text.is_empty() && end.is_finite() && end > line.time).then(
        || Word {
            text: line.text.clone(),
            start_time: line.time,
            end_time: end,
            roman: None,
            ruby: None,
        },
    )
}

/// Published timed text is the concatenation of its normalized words. Derive
/// UTF-8 offsets once without searching repeated text or cloning Word strings.
pub fn word_spans(line: &LyricLine) -> impl Iterator<Item = (std::ops::Range<usize>, &Word)> {
    let mut offset = 0;
    line.words.iter().filter_map(move |word| {
        let start = offset;
        offset += word.text.len();
        debug_assert_eq!(line.text.get(start..offset), Some(word.text.as_str()));
        (start != offset).then_some((start..offset, word))
    })
}

fn split(word: &Word) -> Vec<Word> {
    if word.roman.is_some() || word.ruby.is_some() {
        return vec![word.clone()];
    }
    let length = word
        .text
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(char::len_utf16)
        .sum::<usize>()
        .max(1) as f64;
    let duration = word.end_time - word.start_time;
    let mut offset = 0.;
    let mut result = Vec::new();
    let mut push = |text: String, units: usize| {
        let start = word.start_time + duration * offset / length;
        offset += units as f64;
        result.push(Word {
            text,
            start_time: start,
            end_time: word.start_time + duration * offset / length,
            roman: None,
            ruby: None,
        });
    };
    let mut cursor = 0;
    while cursor < word.text.len() {
        let remainder = &word.text[cursor..];
        let whitespace = remainder.starts_with(char::is_whitespace);
        let end = remainder
            .char_indices()
            .find(|(_, ch)| ch.is_whitespace() != whitespace)
            .map_or(remainder.len(), |(index, _)| index);
        let part = &remainder[..end];
        if whitespace {
            push(" ".into(), 0);
        } else if part.chars().all(cjk) {
            for ch in part.chars() {
                push(ch.to_string(), ch.len_utf16());
            }
        } else {
            push(part.into(), part.encode_utf16().count());
        }
        cursor += end;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_lyric_json_defaults_new_rich_fields() {
        let line: sumi_application::application::lyrics::LyricLine = serde_json::from_str(
            r#"{"time":1.0,"end_time":2.0,"text":"歌","translated":null,"roman":null,"words":[{"start_time":1.0,"end_time":2.0,"text":"歌"}]}"#,
        )
        .unwrap();
        assert_eq!(line.speaker, None);
        assert!(line.background.is_empty());
        let word = &line.words.unwrap()[0];
        assert_eq!(word.roman, None);
        assert_eq!(word.ruby, None);
    }

    #[test]
    fn automatic_alignment_uses_ttml_agent_order_and_explicit_choice_wins() {
        let left = LyricLine {
            time: 1.,
            end_time: None,
            text: "left".into(),
            translated: None,
            roman: None,
            words: vec![],
            speaker: Some(0),
            background: vec![],
        };
        let right = LyricLine {
            speaker: Some(1),
            ..left.clone()
        };
        use crate::preferences::LyricAlignment as A;
        assert_eq!(alignment(&left, A::Auto), A::Left);
        assert_eq!(alignment(&right, A::Auto), A::Right);
        assert_eq!(alignment(&right, A::Center), A::Center);
    }

    #[test]
    fn background_vocals_remain_visible_when_auxiliary_rows_are_hidden() {
        let line = LyricLine {
            time: 1.,
            end_time: None,
            text: "main".into(),
            translated: None,
            roman: None,
            words: vec![],
            speaker: None,
            background: vec![sumi_application::application::lyrics::LyricSubline {
                time: 1.5,
                end_time: Some(2.),
                text: "echo".into(),
                speaker: None,
                words: None,
            }],
        };
        assert_eq!(
            secondary_lines(&line, false, false).collect::<Vec<_>>(),
            [(SecondaryKind::Background, "echo")]
        );
    }

    #[test]
    fn lyric_lookup_handles_leading_silence_exact_boundary_and_backward_seek() {
        let lines = [
            LyricLine {
                time: 2.,
                end_time: None,
                text: "first".into(),
                translated: None,
                roman: None,
                words: vec![],
                speaker: None,
                background: vec![],
            },
            LyricLine {
                time: 5.,
                end_time: None,
                text: "second".into(),
                translated: None,
                roman: None,
                words: vec![],
                speaker: None,
                background: vec![],
            },
        ];
        assert_eq!(active_line(&lines, 1.99), None);
        assert_eq!(active_line(&lines, 2.), Some(0));
        assert_eq!(active_line(&lines, 5.), Some(1));
        assert_eq!(active_line(&lines, 4.), Some(0));
    }

    #[test]
    fn cjk_atoms_keep_source_timing_while_whitespace_has_no_duration() {
        let source = Word {
            text: "月明かり slowly 照らして".into(),
            start_time: 10.,
            end_time: 24.,
            roman: None,
            ruby: None,
        };
        let atoms = split(&source);
        assert_eq!(atoms.len(), 11);
        assert_eq!(atoms[0].text, "月");
        assert_eq!((atoms[0].start_time, atoms[0].end_time), (10., 11.));
        assert_eq!((atoms[4].start_time, atoms[4].end_time), (14., 14.));
        assert_eq!((atoms[5].start_time, atoms[5].end_time), (14., 20.));
        assert_eq!(atoms.last().unwrap().end_time, 24.);
        assert_eq!(
            atoms.iter().map(|w| w.text.as_str()).collect::<String>(),
            source.text
        );
    }

    #[test]
    fn annotated_words_keep_their_word_scope_during_grapheme_normalization() {
        let line = LyricLine {
            time: 0.,
            end_time: Some(2.),
            text: "漢字AB".into(),
            translated: None,
            roman: None,
            words: vec![
                Word {
                    text: "漢字".into(),
                    start_time: 0.,
                    end_time: 1.,
                    roman: Some("kanji".into()),
                    ruby: Some("かんじ".into()),
                },
                Word {
                    text: "AB".into(),
                    start_time: 1.,
                    end_time: 2.,
                    roman: None,
                    ruby: None,
                },
            ],
            speaker: None,
            background: vec![],
        };
        let normalized = prepare(vec![line]).pop().unwrap();
        assert_eq!(normalized.words[0].text, "漢字");
        assert_eq!(normalized.words[0].roman.as_deref(), Some("kanji"));
        assert_eq!(normalized.words[0].ruby.as_deref(), Some("かんじ"));
        assert_eq!(normalized.text, "漢字AB");
    }

    #[test]
    fn single_word_ttml_keeps_annotations_through_display_preparation() {
        let xml = r#"<tt xmlns:tts="urn:tts"><body>
            <p begin="1s" end="3s"><span begin="1s" end="3s"><span tts:ruby="container"><span tts:ruby="base">漢字</span><span tts:ruby="text">かんじ</span></span><span role="x-roman">kanji</span></span></p>
            <p begin="4s" end="6s"><span begin="4s" end="6s"><span tts:ruby="container"><span tts:ruby="base">未来</span><span tts:ruby="text">みらい</span></span><span role="x-roman">mirai</span></span></p>
            </body></tt>"#;
        let parsed =
            sumi_application::application::lyrics::read_lyric_lines_from_source(xml, "ttml")
                .unwrap();
        assert!(
            parsed
                .iter()
                .all(|line| line.words.as_ref().unwrap().len() == 1)
        );
        let shown = prepare(
            parsed
                .iter()
                .map(|line| LyricLine {
                    time: line.time,
                    end_time: line.end_time,
                    text: line.text.clone(),
                    translated: line.translated.clone(),
                    roman: line.roman.clone(),
                    words: line.words.clone().unwrap_or_default(),
                    speaker: line.speaker,
                    background: line.background.clone(),
                })
                .collect(),
        );
        for (raw, shown) in parsed.iter().zip(shown) {
            assert_eq!(Some(&shown.words), raw.words.as_ref());
            assert_eq!(shown.text, raw.text);
            assert!(estimated_word(&shown, 10.).is_none());
        }
    }

    #[test]
    fn display_normalization_does_not_change_the_service_snapshot() {
        let raw = LyricLine {
            time: 0.,
            end_time: Some(4.),
            text: "月\n夜色\nA".into(),
            translated: Some("One\n静かな夜\n月".into()),
            roman: None,
            words: vec![Word {
                text: "月\n夜色\nA".into(),
                start_time: 0.,
                end_time: 4.,
                roman: None,
                ruby: None,
            }],
            speaker: None,
            background: vec![],
        };
        let shown = prepare(vec![raw.clone()]);
        assert_eq!(shown[0].text, "月 夜色 A");
        assert_eq!(shown[0].translated.as_deref(), Some("One 静かな夜 月"));
        assert!(!shown[0].words.is_empty());
        assert_eq!(shown[0].words.first().unwrap().start_time, 0.);
        assert_eq!(shown[0].words.last().unwrap().end_time, 4.);
        assert_eq!(raw.text, "月\n夜色\nA");
        assert_eq!(raw.words.len(), 1);
    }

    #[test]
    fn secondary_rows_keep_translation_then_romanization_and_independent_visibility() {
        let line = LyricLine {
            time: 0.,
            end_time: None,
            text: "夜".into(),
            words: Vec::new(),
            translated: Some("Night".into()),
            roman: Some("Yoru".into()),
            speaker: None,
            background: vec![],
        };
        assert_eq!(
            secondary_lines(&line, true, true)
                .map(|(_, text)| text)
                .collect::<Vec<_>>(),
            ["Night", "Yoru"]
        );
        assert_eq!(
            secondary_lines(&line, false, true)
                .map(|(_, text)| text)
                .collect::<Vec<_>>(),
            ["Yoru"]
        );
        assert_eq!(
            secondary_lines(&line, true, false)
                .map(|(_, text)| text)
                .collect::<Vec<_>>(),
            ["Night"]
        );
        assert_eq!(secondary_lines(&line, false, false).count(), 0);
    }
}
