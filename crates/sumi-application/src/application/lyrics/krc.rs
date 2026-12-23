//! Kugou KRC lyrics use a masked zlib stream and line-relative word times.
use super::{
    LyricLine, MAX_LYRIC_INPUT_BYTES,
    budget::Budget,
    parsers::{TimedWordList, join_words, parse_ms_pair_line, sort_lines},
};
use base64::Engine;
use flate2::{Decompress, FlushDecompress, Status};
use serde::{
    Deserialize,
    de::{Deserializer, SeqAccess, Visitor},
};
use serde_json::value::RawValue;

const MASK: &[u8; 16] = b"@Gaw^2tGQ61-\xce\xd2ni";

pub(crate) fn decode(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_LYRIC_INPUT_BYTES {
        return Err("KRC container exceeds the input byte limit".into());
    }
    let payload = bytes.strip_prefix(b"krc1").ok_or("Invalid KRC header")?;
    let compressed: Vec<u8> = payload
        .iter()
        .zip(MASK.iter().cycle())
        .map(|(byte, mask)| byte ^ mask)
        .collect();
    let mut decoder = Decompress::new(true);
    let mut output = Vec::new();
    let mut chunk = [0u8; 8192];
    // A successful short read can also mean a truncated stream. Require the zlib trailer.
    loop {
        let consumed = decoder.total_in() as usize;
        let status = decoder
            .decompress(&compressed[consumed..], &mut chunk, FlushDecompress::None)
            .map_err(|_| "Corrupt KRC zlib stream")?;
        let produced = decoder.total_out() as usize - output.len();
        if produced > MAX_LYRIC_INPUT_BYTES - output.len() {
            return Err("Decompressed KRC exceeds the input byte limit".into());
        }
        output.extend_from_slice(&chunk[..produced]);
        if status == Status::StreamEnd {
            if decoder.total_in() as usize != compressed.len() {
                return Err("Unexpected data after KRC zlib stream".into());
            }
            return String::from_utf8(output).map_err(|_| "Invalid KRC UTF-8".into());
        }
        if produced == 0 && decoder.total_in() as usize == consumed {
            return Err("Truncated KRC zlib stream".into());
        }
    }
}

fn word_timing(tag: &str) -> Option<(f64, f64)> {
    let (offset, rest) = tag.split_once(',')?;
    let (duration, flag) = rest.split_once(',')?;
    flag.parse::<u32>().ok()?;
    Some((
        f64::from(offset.parse::<u32>().ok()?),
        f64::from(duration.parse::<u32>().ok()?),
    ))
}

const DISCLAIMER_KEYWORDS: &[&str] = &[
    "著作权",
    "版权所有",
    "未经许可",
    "大模型提供",
    "机器翻译",
    "TME AI",
];

fn is_placeholder_aux_text(text: &str) -> bool {
    text.chars().all(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '/' | '\\' | '_' | '.' | '-' | '—' | '~' | '～' | '·' | '•' | '…'
            )
    })
}

fn clean_aux_text(raw: &str, filter_disclaimers: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || is_placeholder_aux_text(trimmed) {
        return None;
    }
    if filter_disclaimers
        && DISCLAIMER_KEYWORDS
            .iter()
            .any(|keyword| trimmed.contains(keyword))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

// Borrow array elements from the input. Building an entire JSON tree here
// allocates one Vec per subtitle row before the lyric budget can run.
fn visit_array<'de>(
    value: &'de RawValue,
    limit: usize,
    visit: impl FnMut(&'de RawValue) -> Option<()>,
) -> Option<()> {
    struct Bounded<F>(usize, F);
    impl<'de, F: FnMut(&'de RawValue) -> Option<()>> Visitor<'de> for Bounded<F> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a bounded KRC language array")
        }
        fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<(), A::Error> {
            while let Some(raw) = seq.next_element::<&RawValue>()? {
                if self.0 == 0 || (self.1)(raw).is_none() {
                    return Err(serde::de::Error::custom(
                        "KRC language array exceeds its limit",
                    ));
                }
                self.0 -= 1;
            }
            Ok(())
        }
    }
    serde_json::Deserializer::from_str(value.get())
        .deserialize_seq(Bounded(limit, visit))
        .ok()
}

fn parse_language_rows(value: &RawValue) -> Option<Vec<String>> {
    let mut output = Vec::new();
    let mut parts_left = super::MAX_LYRIC_WORDS;
    visit_array(value, super::MAX_LYRIC_LINES, |row| {
        let mut text = String::new();
        if row.get().starts_with('[') {
            visit_array(row, parts_left, |part| {
                parts_left -= 1;
                if let Ok(piece) = serde_json::from_str::<String>(part.get()) {
                    text.push_str(&piece);
                }
                Some(())
            })?;
        } else if let Ok(piece) = serde_json::from_str::<String>(row.get()) {
            text = piece;
        }
        output.push(text);
        Some(())
    })?;
    Some(output)
}

#[derive(Deserialize)]
struct LanguageTag<'a> {
    #[serde(borrow)]
    content: &'a RawValue,
}

#[derive(Deserialize)]
struct LanguageTrack<'a> {
    #[serde(rename = "type")]
    kind: u8,
    #[serde(borrow, rename = "lyricContent")]
    rows: &'a RawValue,
}

#[derive(Default)]
struct Languages {
    translations: Vec<String>,
    romanizations: Vec<String>,
}

impl Languages {
    fn read_tag(&mut self, line: &str) -> Option<()> {
        let inner = line.strip_prefix('[')?.strip_suffix(']')?;
        let (key, raw_value) = inner.split_once(':')?;
        if !key.trim().eq_ignore_ascii_case("language") {
            return None;
        }
        let value = raw_value.trim();
        let decoded;
        let bytes = if value.starts_with('{') {
            value.as_bytes()
        } else {
            let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
            decoded = base64::engine::general_purpose::STANDARD
                .decode(&compact)
                .or_else(|_| {
                    base64::engine::general_purpose::STANDARD_NO_PAD
                        .decode(compact.trim_end_matches('='))
                })
                .ok()?;
            &decoded
        };
        let tag: LanguageTag<'_> = serde_json::from_slice(bytes).ok()?;
        visit_array(tag.content, super::MAX_LYRIC_LINES, |item| {
            let Ok(track) = serde_json::from_str::<LanguageTrack<'_>>(item.get()) else {
                return Some(());
            };
            let target = match track.kind {
                1 if self.translations.is_empty() => &mut self.translations,
                0 if self.romanizations.is_empty() => &mut self.romanizations,
                _ => return Some(()),
            };
            if let Some(rows) = parse_language_rows(track.rows) {
                *target = rows;
            }
            Some(())
        })
    }
}

pub(super) fn parse(text: &str, budget: &mut Budget) -> Result<Vec<LyricLine>, String> {
    let mut lines = Vec::new();
    let mut languages = Languages::default();
    let rows = text.trim_start_matches('\u{feff}').lines().map(str::trim);
    // Tags can follow the body. Only timed rows consume language slots, including
    // rows whose duration or individual words turn out to be unusable.
    for row in rows.clone() {
        languages.read_tag(row);
        if !languages.translations.is_empty() && !languages.romanizations.is_empty() {
            break;
        }
    }
    let Languages {
        translations,
        romanizations,
    } = languages;
    for (index, (start, duration, body)) in rows.filter_map(parse_ms_pair_line).enumerate() {
        let end = start + duration;
        if start < 0.0 || !end.is_finite() || end <= start {
            continue;
        }
        let mut words = TimedWordList::default();
        for segment in body.split('<').skip(1) {
            let Some((tag, word)) = segment.split_once('>') else {
                continue;
            };
            let Some((offset, length)) = word_timing(tag) else {
                continue;
            };
            if word.is_empty() || offset >= duration {
                continue;
            }
            words.push(
                (start + offset) / 1000.0,
                (start + offset + length).min(end) / 1000.0,
                word,
                budget,
            )?;
        }
        let words = words.finish();
        if words.is_empty() {
            continue;
        }
        budget.lines(1)?;
        let translated = translations
            .get(index)
            .and_then(|row| clean_aux_text(row, true));
        let roman = romanizations
            .get(index)
            .and_then(|row| clean_aux_text(row, false));
        for value in [&translated, &roman].into_iter().flatten() {
            budget.text(value.len())?;
        }
        lines.push(LyricLine {
            time: start / 1000.0,
            end_time: Some(end / 1000.0),
            text: join_words(&words, budget)?,
            translated,
            roman,
            words: Some(words),
            speaker: None,
            background: Vec::new(),
        });
    }
    Ok(sort_lines(lines))
}

#[cfg(test)]
mod tests {
    use super::super::budget::Limits;
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    // Independent Python zlib fixture, including a UTF-8 word after two mask cycles.
    const SAMPLE: &str =
        "6b72633138dbea416a0644975027801bc8e8c829f6c6fc30f8b0f97ec15333cbf33d376440def47e12";

    #[test]
    fn decodes_relative_word_times_and_preserves_spacing() {
        let text = decode(&hex::decode(SAMPLE).unwrap()).unwrap();
        assert_eq!(text, "[1100,1100]<0,500,0>Hi <700,400,0>猫");
        let lines = parse(&text, &mut Budget::default()).unwrap();
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!((line.time, line.end_time), (1.1, Some(2.2)));
        assert_eq!(line.text, "Hi 猫");
        let words = line.words.as_ref().unwrap();
        assert_eq!(words.len(), 2);
        assert_eq!((words[0].start_time, words[0].end_time), (1.1, 1.6));
        assert_eq!((words[1].start_time, words[1].end_time), (1.8, 2.2));
    }

    #[test]
    fn rejects_truncation_corruption_trailing_data_and_invalid_utf8() {
        let mut bytes = hex::decode(SAMPLE).unwrap();
        for cut in 0..bytes.len() {
            assert!(decode(&bytes[..cut]).is_err(), "accepted {cut} bytes");
        }
        bytes.push(0);
        assert!(decode(&bytes).is_err());
        bytes.pop();
        *bytes.last_mut().unwrap() ^= 1;
        assert!(decode(&bytes).is_err());
        assert!(decode(&hex::decode("6b72633138db9a785e33744651").unwrap()).is_err());
    }

    #[test]
    fn enforces_the_inflated_size_limit_inclusively() {
        for size in [MAX_LYRIC_INPUT_BYTES, MAX_LYRIC_INPUT_BYTES + 1] {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(&vec![b'x'; size]).unwrap();
            let mut bytes = b"krc1".to_vec();
            bytes.extend(
                encoder
                    .finish()
                    .unwrap()
                    .into_iter()
                    .zip(MASK.iter().cycle())
                    .map(|(byte, mask)| byte ^ mask),
            );
            let decoded = decode(&bytes);
            if size == MAX_LYRIC_INPUT_BYTES {
                assert_eq!(decoded.unwrap().len(), size);
            } else {
                assert!(decoded.is_err());
            }
        }
    }

    #[test]
    fn sorts_lines_skips_malformed_times_and_clips_words_to_the_line() {
        let text = "\u{feff}[2000,500]<0,100,0>A<100,50,0> <150,600,0>B<500,90,0>C\r\n\
                    [ar:artist]\n[-1,1]<0,1,0>bad\n[1e308,1e308]<0,1,0>bad\n\
                    [10,100]<x,10,0>bad<5,-1,0>bad<9,20,0>好";
        let lines = parse(text, &mut Budget::default()).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "好");
        assert_eq!(lines[1].text, "A B");
        assert_eq!(lines[1].words.as_ref().unwrap()[1].end_time, 2.5);
    }

    #[test]
    fn charges_words_joined_text_and_lines_to_the_shared_budget() {
        let text = "[0,100]<0,50,0>a<50,50,0>b";
        for limits in [
            Limits {
                words: 1,
                ..Limits::default()
            },
            Limits {
                text: 2,
                ..Limits::default()
            },
            Limits {
                lines: 0,
                ..Limits::default()
            },
        ] {
            assert!(parse(text, &mut Budget::new(limits)).is_err());
        }
    }

    #[test]
    fn language_slots_follow_original_timed_rows_before_filtering_and_sorting() {
        let text = r#"[ar:artist]
[3000,500]<0,200,0>three
[4000,500]<0,200,0>
[4500,0]<0,100,0>invalid
[ti:title]
[1000,500]<0,200,0>one
[language:{"content":[{"type":1,"lyricContent":[["T1"],["T2"],["T3"],["T4"]]},{"type":0,"lyricContent":[["R1"],["R2"],["R3"],["R4"]]}]}]"#;
        let lines = parse(text, &mut Budget::default()).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "one");
        assert_eq!(lines[0].translated.as_deref(), Some("T4"));
        assert_eq!(lines[0].roman.as_deref(), Some("R4"));
        assert_eq!(lines[1].translated.as_deref(), Some("T1"));
        assert_eq!(lines[1].roman.as_deref(), Some("R1"));
    }

    #[test]
    fn oversized_language_tracks_are_discarded_without_losing_the_body_or_other_track() {
        for oversized in [
            format!(
                r#"[["partial"],{}]"#,
                vec!["[]"; super::super::MAX_LYRIC_LINES].join(",")
            ),
            format!(
                r#"[["partial"],[{}]]"#,
                vec![r#""x""#; super::super::MAX_LYRIC_WORDS].join(",")
            ),
        ] {
            let tag = format!(
                r#"{{"content":[{{"type":1,"lyricContent":{oversized}}},{{"type":0,"lyricContent":[["a","b"]]}}]}}"#
            );
            serde_json::from_str::<LanguageTag<'_>>(&tag).unwrap();
            for encoded in [
                tag.clone(),
                base64::engine::general_purpose::STANDARD.encode(&tag),
            ] {
                let text = format!("[language:{encoded}]\n[20,1000]<0,10,0>正文");
                let lines =
                    crate::application::lyrics::read_lyric_lines_from_source(&text, "krc").unwrap();
                assert_eq!(lines.len(), 1);
                assert_eq!(lines[0].text, "正文");
                assert_eq!(lines[0].roman.as_deref(), Some("ab"));
                assert!(lines[0].translated.is_none());
            }
        }
    }

    #[test]
    fn parses_base64_language_translations_and_romanizations_and_filters_placeholders() {
        let language_json = serde_json::json!({
            "version": 1,
            "content": [
                {
                    "type": 0,
                    "lyricContent": [["se", "ka", "i"], ["a", "ri", "ga", "to"], ["//"]]
                },
                {
                    "type": 1,
                    "lyricContent": [["世界"], ["//"], ["翻译由大模型提供"]]
                }
            ]
        });
        let encoded = base64::engine::general_purpose::STANDARD
            .encode(serde_json::to_vec(&language_json).unwrap());
        let text = format!(
            "[language:{encoded}]\n\
             [1000,1000]<0,500,0>世界\n\
             [2500,1000]<0,500,0>ありがとう\n\
             [4000,1000]<0,500,0>またね\n"
        );
        let lines = parse(&text, &mut Budget::default()).unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].translated.as_deref(), Some("世界"));
        assert_eq!(lines[0].roman.as_deref(), Some("sekai"));
        assert_eq!(lines[1].translated, None);
        assert_eq!(lines[1].roman.as_deref(), Some("arigato"));
        assert_eq!(lines[2].translated, None);
        assert_eq!(lines[2].roman, None);
    }
}
