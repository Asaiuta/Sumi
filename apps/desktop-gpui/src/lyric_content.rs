//! Shared lyric timeline data and display-only normalization. Service data stays
//! unchanged; segmentation runs once when a lyric snapshot is published.

use std::{
    ops::Range,
    sync::{LazyLock, RwLock},
};

use ferrous_opencc::{OpenCC, config::BuiltinConfig};

use crate::preferences::{LyricCjkTransform, LyricProcessing};

pub type Word = sumi_application::application::lyrics::LyricWord;
pub(crate) use exclusion::Filter;
mod exclusion;

static CJK_CONVERTER: LazyLock<RwLock<Option<(LyricCjkTransform, OpenCC)>>> =
    LazyLock::new(|| RwLock::new(None));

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

pub fn prepare_with_options(
    mut lines: Vec<LyricLine>,
    format: sumi_application::application::assets::LyricFormat,
    options: LyricProcessing,
) -> Result<Vec<LyricLine>, String> {
    // SPlayer's parenthetical heuristic is part of its plain/timed lyric
    // parsers. TTML already carries explicit background-vocal roles, so
    // treating arbitrary parenthetical text in TTML as background changes
    // otherwise structured lyrics.
    if options.detect_background
        && matches!(
            format,
            sumi_application::application::assets::LyricFormat::Unknown
                | sumi_application::application::assets::LyricFormat::Lrc
                | sumi_application::application::assets::LyricFormat::Eslrc
                | sumi_application::application::assets::LyricFormat::Yrc
                | sumi_application::application::assets::LyricFormat::Qrc
                | sumi_application::application::assets::LyricFormat::Krc
                | sumi_application::application::assets::LyricFormat::Lys
        )
    {
        for line in &mut lines {
            detect_parenthetical_background(line);
        }
    }

    // SPlayer parses background rows before it transforms lyric text. Keep the
    // same order so parenthetical detection sees the provider's original text.
    if options.cjk_transform != LyricCjkTransform::None {
        with_converter(options.cjk_transform, |converter| {
            for line in &mut lines {
                if line.words.is_empty() {
                    line.text = convert(converter, &line.text);
                } else {
                    for word in &mut line.words {
                        convert_word(converter, word);
                    }
                    line.text = line.words.iter().map(|word| word.text.as_str()).collect();
                }
                if let Some(translation) = &mut line.translated {
                    *translation = convert(converter, translation);
                }
                for subline in &mut line.background {
                    if let Some(words) = &mut subline.words {
                        for word in words.iter_mut() {
                            convert_word(converter, word);
                        }
                        if words.is_empty() {
                            subline.text = convert(converter, &subline.text);
                        } else {
                            subline.text = words.iter().map(|word| word.text.as_str()).collect();
                        }
                    } else {
                        subline.text = convert(converter, &subline.text);
                    }
                }
            }
        })?;
    }
    Ok(prepare(lines))
}

fn convert_word(converter: &OpenCC, word: &mut Word) {
    word.text = convert(converter, &word.text);
    if let Some(ruby) = &mut word.ruby {
        *ruby = convert(converter, ruby);
    }
}

fn with_converter<T>(
    mode: LyricCjkTransform,
    use_converter: impl FnOnce(&OpenCC) -> T,
) -> Result<T, String> {
    if let Ok(converter) = CJK_CONVERTER.read()
        && let Some((cached_mode, converter)) = converter.as_ref()
        && *cached_mode == mode
    {
        return Ok(use_converter(converter));
    }

    let mut cached = CJK_CONVERTER
        .write()
        .map_err(|error| format!("OpenCC converter cache lock failed: {error}"))?;
    if cached
        .as_ref()
        .is_none_or(|(cached_mode, _)| *cached_mode != mode)
    {
        let config =
            opencc_config(mode).ok_or_else(|| "OpenCC conversion is disabled".to_owned())?;
        let converter = OpenCC::from_config(config)
            .map_err(|error| format!("OpenCC initialization failed for {mode:?}: {error}"))?;
        *cached = Some((mode, converter));
    }
    let Some((_, converter)) = cached.as_ref() else {
        return Err(format!("OpenCC converter is missing for {mode:?}"));
    };
    Ok(use_converter(converter))
}

fn convert(converter: &OpenCC, text: &str) -> String {
    if text.chars().any(cjk) {
        converter.convert(text)
    } else {
        text.to_owned()
    }
}

fn opencc_config(mode: LyricCjkTransform) -> Option<BuiltinConfig> {
    match mode {
        LyricCjkTransform::None => None,
        LyricCjkTransform::S2t => Some(BuiltinConfig::S2t),
        LyricCjkTransform::T2s => Some(BuiltinConfig::T2s),
        LyricCjkTransform::S2tw => Some(BuiltinConfig::S2tw),
        LyricCjkTransform::Tw2s => Some(BuiltinConfig::Tw2s),
        LyricCjkTransform::S2hk => Some(BuiltinConfig::S2hk),
        LyricCjkTransform::Hk2s => Some(BuiltinConfig::Hk2s),
        LyricCjkTransform::S2twp => Some(BuiltinConfig::S2twp),
        LyricCjkTransform::Tw2sp => Some(BuiltinConfig::Tw2sp),
        LyricCjkTransform::T2tw => Some(BuiltinConfig::T2tw),
        LyricCjkTransform::Tw2t => Some(BuiltinConfig::Tw2t),
        LyricCjkTransform::T2hk => Some(BuiltinConfig::T2hk),
        LyricCjkTransform::Hk2t => Some(BuiltinConfig::Hk2t),
        LyricCjkTransform::Jp2t => Some(BuiltinConfig::Jp2t),
        LyricCjkTransform::T2jp => Some(BuiltinConfig::T2jp),
    }
}

fn detect_parenthetical_background(line: &mut LyricLine) {
    let original = if line.words.is_empty() {
        line.text.clone()
    } else {
        line.words.iter().map(|word| word.text.as_str()).collect()
    };
    let Some(segments) = classified_parenthetical_segments(&original) else {
        return;
    };
    let whole_background = segments.iter().all(|(background, _)| *background);

    if line.words.is_empty() {
        line.text = segments
            .iter()
            .filter(|(background, _)| !background)
            .map(|(_, range)| &original[range.clone()])
            .collect();
        let background: String = segments
            .iter()
            .filter(|(background, _)| *background)
            .map(|(_, range)| &original[range.clone()])
            .collect();
        if !background.trim().is_empty() {
            line.background
                .push(sumi_application::application::lyrics::LyricSubline {
                    time: line.time,
                    end_time: line.end_time,
                    text: background,
                    speaker: None,
                    words: None,
                });
        }
        return;
    }

    let mut main_words = Vec::new();
    let mut background_words = Vec::new();
    let original_start = line.words.first().map(|word| word.start_time);
    let original_end = line.words.last().map(|word| word.end_time);
    let mut offset = 0;
    for word in &line.words {
        let word_start = offset;
        let word_end = word_start + word.text.len();
        offset = word_end;
        let total_units = word.text.encode_utf16().count().max(1) as f64;
        let duration = word.end_time - word.start_time;
        for (is_background, range) in &segments {
            let start = range.start.max(word_start);
            let end = range.end.min(word_end);
            if start >= end {
                continue;
            }
            let local_start = start - word_start;
            let local_end = end - word_start;
            let text = &word.text[local_start..local_end];
            let before_units = word.text[..local_start].encode_utf16().count() as f64;
            let content_units = text.encode_utf16().count() as f64;
            let output = Word {
                text: text.to_owned(),
                start_time: word.start_time + duration * before_units / total_units,
                end_time: word.start_time + duration * (before_units + content_units) / total_units,
                roman: (local_start == 0 && local_end == word.text.len())
                    .then(|| word.roman.clone())
                    .flatten(),
                ruby: (local_start == 0 && local_end == word.text.len())
                    .then(|| word.ruby.clone())
                    .flatten(),
            };
            if *is_background {
                background_words.push(output);
            } else {
                main_words.push(output);
            }
        }
    }
    if background_words.is_empty() {
        return;
    }
    if whole_background {
        if let (Some(start), Some(first)) = (original_start, background_words.first_mut()) {
            first.start_time = start;
        }
        if let (Some(end), Some(last)) = (original_end, background_words.last_mut()) {
            last.end_time = end;
        }
    }
    line.words = main_words;
    line.text = line.words.iter().map(|word| word.text.as_str()).collect();
    let start = background_words
        .first()
        .map_or(line.time, |word| word.start_time);
    let end = background_words
        .last()
        .map(|word| word.end_time)
        .or(line.end_time);
    let text = background_words
        .iter()
        .map(|word| word.text.as_str())
        .collect();
    let words = background_words
        .into_iter()
        .map(|word| sumi_application::application::lyrics::LyricWord {
            text: word.text,
            start_time: word.start_time,
            end_time: word.end_time,
            roman: word.roman,
            ruby: word.ruby,
        })
        .collect();
    line.background
        .push(sumi_application::application::lyrics::LyricSubline {
            time: start,
            end_time: end,
            text,
            speaker: None,
            words: Some(words),
        });
}

fn classified_parenthetical_segments(text: &str) -> Option<Vec<(bool, Range<usize>)>> {
    let mut stack = Vec::new();
    let mut pairs = Vec::new();
    for (start, ch) in text.char_indices() {
        match ch {
            '(' | '（' => stack.push((ch, start, start + ch.len_utf8())),
            ')' | '）' => {
                let expected = if ch == ')' { '(' } else { '（' };
                if stack.last().is_some_and(|(open, _, _)| *open == expected)
                    && let Some((_, open_start, content_start)) = stack.pop()
                {
                    let content_end = start;
                    let close_end = start + ch.len_utf8();
                    if !text[content_start..content_end].trim().is_empty() {
                        pairs.push((open_start, content_start, content_end, close_end));
                    }
                }
            }
            _ => {}
        }
    }
    if pairs.is_empty() {
        return None;
    }
    let leading = text.len() - text.trim_start().len();
    let pair = pairs
        .iter()
        .find(|(open_start, _, _, close_end)| {
            *open_start == leading && only_trailing_punctuation(&text[*close_end..])
        })
        .or_else(|| {
            pairs
                .iter()
                .filter(|(open_start, _, _, close_end)| {
                    !text[..*open_start].trim().is_empty()
                        && only_trailing_punctuation(&text[*close_end..])
                })
                .max_by_key(|(_, _, _, close_end)| *close_end)
        })?;
    let (open_start, content_start, content_end, _) = *pair;
    let original_content = &text[content_start..content_end];
    let content = original_content.trim();
    if content.is_empty() {
        return None;
    }

    let whole_line = open_start == leading;
    let main_end = text[..open_start].trim_end().len();
    if !whole_line
        && text[..main_end]
            .chars()
            .next_back()
            .is_some_and(is_han_character)
        && content.chars().all(is_kana_or_whitespace)
    {
        // Parenthetical kana after Han is commonly ruby/reading notation.
        return None;
    }

    let mut segments = Vec::with_capacity(2);
    if !whole_line && main_end > 0 {
        segments.push((false, 0..main_end));
    }
    let trimmed_start =
        content_start + original_content.len() - original_content.trim_start().len();
    segments.push((true, trimmed_start..trimmed_start + content.len()));
    Some(segments)
}

fn only_trailing_punctuation(text: &str) -> bool {
    text.chars()
        .all(|character| character.is_whitespace() || is_background_punctuation(character))
}

fn is_background_punctuation(character: char) -> bool {
    matches!(
        character,
        '!' | '?' | ',' | '.' | '~' | '！' | '？' | '，' | '。' | '…' | '、' | ':' | '：'
    )
}

fn is_han_character(character: char) -> bool {
    matches!(
        character as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2FA1F
            | 0x30000..=0x323AF
    )
}

fn is_kana_or_whitespace(character: char) -> bool {
    character.is_whitespace()
        || matches!(
            character as u32,
            0x3040..=0x309F
                | 0x30A0..=0x30FF
                | 0x31F0..=0x31FF
                | 0xFF66..=0xFF9D
                | 0x1B000..=0x1B16F
                | 0x1AFF0..=0x1AFFF
        )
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

    fn processing_line(text: &str) -> LyricLine {
        LyricLine {
            time: 1.,
            end_time: Some(5.),
            text: text.into(),
            translated: None,
            roman: None,
            words: Vec::new(),
            speaker: None,
            background: Vec::new(),
        }
    }

    #[test]
    fn background_detection_matches_full_line_and_trailing_parenthetical_rules() {
        let inline = processing_line("主唱（回声）后续");
        let shown = prepare_with_options(
            vec![inline.clone()],
            sumi_application::application::assets::LyricFormat::Lrc,
            LyricProcessing::default(),
        )
        .unwrap();
        assert_eq!(shown[0].text, "主唱（回声）后续");
        assert!(shown[0].background.is_empty());

        let trailing = prepare_with_options(
            vec![processing_line("主唱（回声）！")],
            sumi_application::application::assets::LyricFormat::Lrc,
            LyricProcessing::default(),
        )
        .unwrap();
        assert_eq!(trailing[0].text, "主唱");
        assert_eq!(trailing[0].background[0].text, "回声");
        assert_eq!(trailing[0].background[0].time, 1.);
        assert_eq!(trailing[0].background[0].end_time, Some(5.));

        let full_background = prepare_with_options(
            vec![processing_line("（回声）")],
            sumi_application::application::assets::LyricFormat::Lrc,
            LyricProcessing::default(),
        )
        .unwrap();
        assert!(full_background[0].text.is_empty());
        assert_eq!(full_background[0].background[0].text, "回声");

        let ruby_reading = prepare_with_options(
            vec![processing_line("漢字（かんじ）")],
            sumi_application::application::assets::LyricFormat::Lrc,
            LyricProcessing::default(),
        )
        .unwrap();
        assert_eq!(ruby_reading[0].text, "漢字（かんじ）");
        assert!(ruby_reading[0].background.is_empty());

        let ttml = prepare_with_options(
            vec![inline],
            sumi_application::application::assets::LyricFormat::Ttml,
            LyricProcessing::default(),
        )
        .unwrap();
        assert_eq!(ttml[0].text, "主唱（回声）后续");
        assert!(ttml[0].background.is_empty());

        let ttml_trailing = prepare_with_options(
            vec![processing_line("主唱（回声）")],
            sumi_application::application::assets::LyricFormat::Ttml,
            LyricProcessing::default(),
        )
        .unwrap();
        assert_eq!(ttml_trailing[0].text, "主唱（回声）");
        assert!(ttml_trailing[0].background.is_empty());

        let mut explicit_ttml_background = processing_line("主唱");
        explicit_ttml_background.background =
            vec![sumi_application::application::lyrics::LyricSubline {
                time: 2.,
                end_time: Some(3.),
                text: "回声".into(),
                speaker: None,
                words: None,
            }];
        let explicit_ttml = prepare_with_options(
            vec![explicit_ttml_background],
            sumi_application::application::assets::LyricFormat::Ttml,
            LyricProcessing::default(),
        )
        .unwrap();
        assert_eq!(explicit_ttml[0].background[0].text, "回声");
    }

    #[test]
    fn parenthetical_background_preserves_karaoke_word_timing() {
        let mut line = processing_line("我(看)");
        line.words = vec![Word {
            text: "我(看)".into(),
            start_time: 0.,
            end_time: 4.,
            roman: None,
            ruby: None,
        }];
        let shown = prepare_with_options(
            vec![line],
            sumi_application::application::assets::LyricFormat::Yrc,
            LyricProcessing::default(),
        )
        .unwrap();
        assert_eq!(shown[0].text, "我");
        assert_eq!(
            (shown[0].words[0].start_time, shown[0].words[0].end_time),
            (0., 1.)
        );
        assert_eq!(shown[0].background[0].text, "看");
        let word = &shown[0].background[0].words.as_ref().unwrap()[0];
        assert_eq!((word.start_time, word.end_time), (2., 3.));
    }

    #[test]
    fn opencc_converts_lyric_text_and_ruby_but_leaves_romanization_intact() {
        let mut line = processing_line("头发理发");
        line.words = vec![Word {
            text: "头发理发".into(),
            start_time: 1.,
            end_time: 5.,
            roman: Some("tou fa li fa".into()),
            ruby: Some("汉字".into()),
        }];
        line.background = vec![sumi_application::application::lyrics::LyricSubline {
            time: 1.,
            end_time: Some(5.),
            text: "头发".into(),
            speaker: None,
            words: Some(vec![sumi_application::application::lyrics::LyricWord {
                text: "头发".into(),
                start_time: 1.,
                end_time: 5.,
                roman: Some("tou fa".into()),
                ruby: Some("汉字".into()),
            }]),
        }];
        let shown = prepare_with_options(
            vec![line],
            sumi_application::application::assets::LyricFormat::Yrc,
            LyricProcessing {
                detect_background: false,
                cjk_transform: LyricCjkTransform::S2t,
            },
        )
        .unwrap();
        assert_eq!(shown[0].text, "頭髮理髮");
        assert_eq!(shown[0].words[0].roman.as_deref(), Some("tou fa li fa"));
        assert_eq!(shown[0].words[0].ruby.as_deref(), Some("漢字"));
        let background_word = &shown[0].background[0].words.as_ref().unwrap()[0];
        assert_eq!(background_word.text, "頭髮");
        assert_eq!(background_word.roman.as_deref(), Some("tou fa"));
        assert_eq!(background_word.ruby.as_deref(), Some("漢字"));
        assert_eq!(
            (shown[0].words[0].start_time, shown[0].words[0].end_time),
            (1., 5.)
        );
    }
}
