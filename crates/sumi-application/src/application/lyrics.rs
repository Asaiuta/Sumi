use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

pub(crate) const MAX_LYRIC_INPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_LYRIC_LINES: usize = 20_000;
pub const MAX_LYRIC_WORDS: usize = 100_000;
pub const MAX_LYRIC_AGENTS: u8 = 8;

mod budget;
pub(crate) mod krc;
mod parsers;
use budget::Budget;
pub(crate) mod ttml;

use parsers::{
    parse_ass_lyric_text, parse_eslrc_lyric_text, parse_lys_lyric_text, parse_qrc_lyric_text,
    parse_srt_lyric_text, parse_timed_lyric_text, parse_yrc_lyric_text,
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnlineLyricFormat {
    Yrc,
    Qrc,
    Krc,
    Ttml,
    Lys,
    Eslrc,
    Lrc,
}

impl OnlineLyricFormat {
    pub const DEFAULT_ORDER: [Self; 7] = [
        Self::Yrc,
        Self::Qrc,
        Self::Krc,
        Self::Ttml,
        Self::Lys,
        Self::Eslrc,
        Self::Lrc,
    ];

    pub fn default_order() -> Vec<Self> {
        Self::DEFAULT_ORDER.to_vec()
    }

    /// Preserves caller priorities, removes duplicates, and appends supported
    /// formats that were omitted in the existing parser order.
    pub fn complete_order(format_order: &[Self]) -> Vec<Self> {
        let mut order = Vec::with_capacity(Self::DEFAULT_ORDER.len());
        for format in format_order.iter().copied().chain(Self::DEFAULT_ORDER) {
            if !order.contains(&format) {
                order.push(format);
            }
        }
        order
    }

    pub(crate) fn priority_in(self, format_order: &[Self]) -> usize {
        Self::complete_order(format_order)
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every supported lyric format has a priority")
    }
}

/// The parsed format travels with lyrics; provenance strings are display metadata.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricFormat {
    #[default]
    Unknown,
    Yrc,
    Qrc,
    Krc,
    Ttml,
    Lys,
    Eslrc,
    Lrc,
    Srt,
    Ass,
    Ssa,
}

impl LyricFormat {
    pub(crate) fn from_extension(extension: &str) -> Self {
        match extension {
            "yrc" => Self::Yrc,
            "qrc" => Self::Qrc,
            "krc" => Self::Krc,
            "ttml" => Self::Ttml,
            "lys" => Self::Lys,
            "eslrc" => Self::Eslrc,
            "lrc" => Self::Lrc,
            "srt" => Self::Srt,
            "ass" => Self::Ass,
            "ssa" => Self::Ssa,
            _ => Self::Unknown,
        }
    }

    pub(crate) fn online(self) -> Option<OnlineLyricFormat> {
        Some(match self {
            Self::Yrc => OnlineLyricFormat::Yrc,
            Self::Qrc => OnlineLyricFormat::Qrc,
            Self::Krc => OnlineLyricFormat::Krc,
            Self::Ttml => OnlineLyricFormat::Ttml,
            Self::Lys => OnlineLyricFormat::Lys,
            Self::Eslrc => OnlineLyricFormat::Eslrc,
            Self::Lrc => OnlineLyricFormat::Lrc,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Yrc => "YRC",
            Self::Qrc => "QRC",
            Self::Krc => "KRC",
            Self::Ttml => "TTML",
            Self::Lys => "LYS",
            Self::Eslrc => "ESLRC",
            Self::Lrc => "LRC",
            Self::Srt => "SRT",
            Self::Ass => "ASS",
            Self::Ssa => "SSA",
            Self::Unknown => "LYRIC",
        }
    }
}

impl From<OnlineLyricFormat> for LyricFormat {
    fn from(format: OnlineLyricFormat) -> Self {
        match format {
            OnlineLyricFormat::Yrc => Self::Yrc,
            OnlineLyricFormat::Qrc => Self::Qrc,
            OnlineLyricFormat::Krc => Self::Krc,
            OnlineLyricFormat::Ttml => Self::Ttml,
            OnlineLyricFormat::Lys => Self::Lys,
            OnlineLyricFormat::Eslrc => Self::Eslrc,
            OnlineLyricFormat::Lrc => Self::Lrc,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParsedLyricPayload {
    pub lines: Vec<LyricLine>,
    pub format: Option<OnlineLyricFormat>,
    pub instrumental: bool,
}

const MAX_INSTRUMENTAL_PLACEHOLDER_LINES: usize = 16;

const INSTRUMENTAL_CREDIT_LABELS: &[&str] = &[
    "词",
    "曲",
    "作词",
    "作曲",
    "编曲",
    "演唱",
    "原唱",
    "制作",
    "制作人",
    "录音",
    "混音",
    "母带",
    "监制",
    "出品",
    "发行",
    "和声",
    "翻译",
    "歌手",
    "专辑",
    "词曲",
    "作詞",
    "編曲",
    "製作",
    "錄音",
    "監製",
    "發行",
    "翻譯",
    "lyrics",
    "lyricist",
    "composer",
    "composed by",
    "arranger",
    "arranged by",
    "artist",
    "producer",
    "mixed by",
    "mastered by",
    "vocals",
    "album",
];

fn is_credit_or_header_line(index: usize, text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if let Some((prefix, value)) = trimmed.split_once([':', '：']) {
        let label = prefix.trim().to_ascii_lowercase();
        if !value.trim().is_empty() && INSTRUMENTAL_CREDIT_LABELS.contains(&label.as_str()) {
            return true;
        }
    }
    index == 0 && trimmed.contains(" - ")
}

fn is_instrumental_notice(text: &str) -> bool {
    let trimmed = text.trim().trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '[' | ']'
                    | '('
                    | ')'
                    | '（'
                    | '）'
                    | '【'
                    | '】'
                    | '~'
                    | '～'
                    | '.'
                    | '。'
                    | '!'
                    | '！'
                    | ','
                    | '，'
                    | '·'
                    | '-'
            )
    });
    if trimmed.is_empty() {
        return false;
    }
    let compact: String = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = compact.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "纯音乐"
            | "純音樂"
            | "暂无歌词"
            | "暫無歌詞"
            | "无歌词"
            | "無歌詞"
            | "pure music"
            | "pure music, please enjoy"
            | "pure music please enjoy"
            | "instrumental"
            | "instrumental music"
            | "no lyrics"
            | "no lyric"
    ) {
        return true;
    }
    if trimmed.contains("纯音乐")
        && (trimmed.contains("请欣赏")
            || trimmed.contains("请您欣赏")
            || trimmed.contains("敬请欣赏")
            || trimmed.contains("没有填词")
            || trimmed.contains("无歌词")
            || trimmed.contains("暂无歌词"))
    {
        return true;
    }
    trimmed.contains("純音樂")
        && (trimmed.contains("請欣賞")
            || trimmed.contains("請您欣賞")
            || trimmed.contains("敬請欣賞")
            || trimmed.contains("沒有填詞")
            || trimmed.contains("無歌詞")
            || trimmed.contains("暫無歌詞"))
}

/// Returns true when the entire parsed lyric track is only an instrumental/no-lyric
/// placeholder notice (optionally accompanied by leading title/credit lines).
pub(crate) fn is_instrumental_placeholder(lines: &[LyricLine]) -> bool {
    if lines.is_empty() || lines.len() > MAX_INSTRUMENTAL_PLACEHOLDER_LINES {
        return false;
    }
    let mut saw_notice = false;
    for (index, line) in lines.iter().enumerate() {
        let text = line.text.trim();
        if text.is_empty() {
            continue;
        }
        if is_instrumental_notice(text) {
            saw_notice = true;
            continue;
        }
        if is_credit_or_header_line(index, text) {
            continue;
        }
        return false;
    }
    saw_notice
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LyricWord {
    pub start_time: f64,
    pub end_time: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roman: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruby: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LyricSubline {
    pub time: f64,
    pub end_time: Option<f64>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<LyricWord>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    pub time: f64,
    pub end_time: Option<f64>,
    pub text: String,
    pub translated: Option<String>,
    pub roman: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<LyricWord>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<LyricSubline>,
}

pub(crate) fn validate_lyric_lines(lines: &[LyricLine]) -> Result<(), String> {
    validate_with_auxiliary(lines, |_, line| {
        [line.translated.as_deref(), line.roman.as_deref()]
    })
}

/// Validate the final tracks before copying borrowed auxiliary text into the result.
pub(super) fn validate_with_auxiliary<'a>(
    lines: &'a [LyricLine],
    auxiliary: impl Fn(usize, &'a LyricLine) -> [Option<&'a str>; 2],
) -> Result<(), String> {
    let mut budget = Budget::default();
    budget.lines(lines.len())?;
    for (index, line) in lines.iter().enumerate() {
        if line
            .speaker
            .is_some_and(|speaker| speaker >= MAX_LYRIC_AGENTS)
        {
            return Err("Lyric speaker index exceeds the supported agent limit".into());
        }
        budget.text(line.text.len())?;
        for text in auxiliary(index, line).into_iter().flatten() {
            budget.text(text.len())?;
        }
        if let Some(words) = &line.words {
            for word in words {
                budget.word(word.text.len())?;
                for text in [word.roman.as_deref(), word.ruby.as_deref()]
                    .into_iter()
                    .flatten()
                {
                    budget.text(text.len())?;
                }
            }
        }
        for subline in &line.background {
            if subline
                .speaker
                .is_some_and(|speaker| speaker >= MAX_LYRIC_AGENTS)
            {
                return Err(
                    "Background lyric speaker index exceeds the supported agent limit".into(),
                );
            }
            budget.lines(1)?;
            budget.text(subline.text.len())?;
            if let Some(words) = &subline.words {
                for word in words {
                    budget.word(word.text.len())?;
                    for text in [word.roman.as_deref(), word.ruby.as_deref()]
                        .into_iter()
                        .flatten()
                    {
                        budget.text(text.len())?;
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn read_lyric_lines_from_payload(payload: &JsonValue) -> Result<Vec<LyricLine>, String> {
    Ok(read_lyric_payload(payload, &OnlineLyricFormat::DEFAULT_ORDER)?.lines)
}

pub(crate) fn read_lyric_payload(
    payload: &JsonValue,
    format_order: &[OnlineLyricFormat],
) -> Result<ParsedLyricPayload, String> {
    let body = payload.get("data").unwrap_or(payload);
    if body
        .get("nolyric")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
    {
        return Ok(ParsedLyricPayload {
            lines: Vec::new(),
            format: None,
            instrumental: true,
        });
    }
    let mut budget = Budget::default();
    // Account all payload tracks together before parsing or copying any text.
    for key in [
        "tlyric", "romalrc", "ytlrc", "yromalrc", "yrc", "klyric", "krc", "ttml", "lys", "eslrc",
        "lrc",
    ] {
        if let Some(text) = read_payload_lyric(body, key) {
            budget.input(text.len())?;
        }
    }
    let mut auxiliary = |key| -> Result<Vec<LyricLine>, String> {
        read_payload_lyric(body, key)
            .map(|text| parse_timed_lyric_text(text, &mut budget))
            .unwrap_or_else(|| Ok(Vec::new()))
    };
    let translated_lines = auxiliary("tlyric")?;
    let roman_lines = auxiliary("romalrc")?;
    let y_translated_lines = auxiliary("ytlrc")?;
    let y_roman_lines = auxiliary("yromalrc")?;
    let mut ttml_error = None;

    for format in OnlineLyricFormat::complete_order(format_order) {
        let Some(text) = payload_text_for_format(body, format) else {
            continue;
        };
        let parsed = match format {
            OnlineLyricFormat::Yrc => parse_yrc_lyric_text(text, &mut budget)?,
            OnlineLyricFormat::Qrc => parse_qrc_lyric_text(text, &mut budget)?,
            OnlineLyricFormat::Krc => krc::parse(text, &mut budget)?,
            OnlineLyricFormat::Ttml => match ttml::parse(text, &mut budget) {
                Ok(lines) => lines,
                Err(ttml::ParseError::Invalid(error)) => {
                    ttml_error = Some(error);
                    continue;
                }
                Err(ttml::ParseError::Budget(error)) => return Err(error.into()),
            },
            OnlineLyricFormat::Lys => parse_lys_lyric_text(text, &mut budget)?,
            OnlineLyricFormat::Eslrc => parse_eslrc_lyric_text(text, &mut budget)?,
            OnlineLyricFormat::Lrc => parse_timed_lyric_text(text, &mut budget)?,
        };
        if parsed.is_empty() {
            continue;
        }

        let has_words = parsed
            .first()
            .and_then(|line| line.words.as_ref())
            .is_some();
        let mut merged = parsed;
        merge_translated_lyric_lines(&mut merged, &translated_lines, &mut budget)?;
        if has_words {
            merged = merge_extra_lyric_lines(
                merged,
                &y_translated_lines,
                ExtraLyricKind::Translated,
                &mut budget,
            )?;
            merged = merge_extra_lyric_lines(
                merged,
                &y_roman_lines,
                ExtraLyricKind::Roman,
                &mut budget,
            )?;
        } else {
            merged =
                merge_extra_lyric_lines(merged, &roman_lines, ExtraLyricKind::Roman, &mut budget)?;
        }
        if let Some(error) = ttml_error.as_deref() {
            log::warn!(
                "Ignoring invalid TTML lyrics in provider payload after using another format: {error}"
            );
        }
        if is_instrumental_placeholder(&merged) {
            return Ok(ParsedLyricPayload {
                lines: Vec::new(),
                format: None,
                instrumental: true,
            });
        }
        return Ok(ParsedLyricPayload {
            lines: merged,
            format: Some(format),
            instrumental: false,
        });
    }

    match ttml_error {
        Some(error) => Err(error),
        None => Ok(ParsedLyricPayload {
            lines: Vec::new(),
            format: None,
            instrumental: false,
        }),
    }
}

fn payload_text_for_format(body: &JsonValue, format: OnlineLyricFormat) -> Option<&str> {
    let key = match format {
        OnlineLyricFormat::Yrc => "yrc",
        OnlineLyricFormat::Qrc => "klyric",
        OnlineLyricFormat::Krc => "krc",
        OnlineLyricFormat::Ttml => "ttml",
        OnlineLyricFormat::Lys => "lys",
        OnlineLyricFormat::Eslrc => "eslrc",
        OnlineLyricFormat::Lrc => "lrc",
    };
    read_payload_lyric(body, key)
}

pub fn read_lyric_lines_from_source(lyric: &str, source: &str) -> Result<Vec<LyricLine>, String> {
    parse_source(lyric, source, &mut Budget::default())
}

fn parse_source(lyric: &str, source: &str, budget: &mut Budget) -> Result<Vec<LyricLine>, String> {
    budget.input(lyric.len())?;
    match source {
        "ttml" => ttml::parse(lyric, budget).map_err(String::from),
        "yrc" => parse_yrc_lyric_text(lyric, budget),
        "qrc" | "klyric" => parse_qrc_lyric_text(lyric, budget),
        "krc" => krc::parse(lyric, budget),
        "lys" => parse_lys_lyric_text(lyric, budget),
        "eslrc" => parse_eslrc_lyric_text(lyric, budget),
        "srt" => parse_srt_lyric_text(lyric, budget),
        "ass" | "ssa" => parse_ass_lyric_text(lyric, budget),
        _ => {
            let timed = parse_timed_lyric_text(lyric, budget)?;
            if source != "embedded" || !timed.is_empty() {
                return Ok(timed);
            }
            let mut lines = Vec::new();
            for text in lyric
                .lines()
                .map(str::trim)
                .filter(|text| !text.is_empty() && !text.starts_with('['))
            {
                budget.lines(1)?;
                budget.text(text.len())?;
                lines.push(LyricLine {
                    time: lines.len() as f64 * 5.0,
                    end_time: None,
                    text: text.to_owned(),
                    translated: None,
                    roman: None,
                    words: None,
                    speaker: None,
                    background: Vec::new(),
                });
            }
            Ok(lines)
        }
    }
}

pub fn read_embedded_lyric_lines(lyric: &str) -> Vec<LyricLine> {
    read_lyric_lines_from_source(lyric, "embedded").unwrap_or_default()
}

fn read_payload_lyric<'a>(body: &'a JsonValue, key: &str) -> Option<&'a str> {
    let value = body.get(key)?;
    value
        .as_str()
        .or_else(|| value.get("lyric").and_then(JsonValue::as_str))
}

/// Keep a valid primary LRC even when the optional provider translation exceeds
/// the remaining shared parser budget. Never publish a partially merged track.
pub(crate) fn read_translated_lrc(
    main: &str,
    translation: Option<&str>,
) -> Result<Vec<LyricLine>, String> {
    let mut budget = Budget::default();
    let mut lines = parse_source(main, "lrc", &mut budget)?;
    if let Some(text) = translation.filter(|_| !lines.is_empty()) {
        let result = parse_source(text, "lrc", &mut budget)
            .and_then(|extra| merge_translated_lyric_lines(&mut lines, &extra, &mut budget));
        if result.is_err() {
            for line in &mut lines {
                line.translated = None;
            }
        }
    }
    Ok(lines)
}

fn merge_translated_lyric_lines(
    base_lines: &mut [LyricLine],
    translated_lines: &[LyricLine],
    budget: &mut Budget,
) -> Result<(), String> {
    if translated_lines.is_empty() {
        return Ok(());
    }
    for line in base_lines {
        if let Some(nearest) = nearest_line(line, translated_lines, 1.2) {
            budget.text(nearest.text.len())?;
            line.translated = Some(nearest.text.clone());
        }
    }
    Ok(())
}

enum ExtraLyricKind {
    Translated,
    Roman,
}

fn merge_extra_lyric_lines(
    base_lines: Vec<LyricLine>,
    extra_lines: &[LyricLine],
    kind: ExtraLyricKind,
    budget: &mut Budget,
) -> Result<Vec<LyricLine>, String> {
    if base_lines.is_empty() || extra_lines.is_empty() {
        return Ok(base_lines);
    }

    base_lines
        .into_iter()
        .map(|mut line| {
            if let Some(nearest) = nearest_line(&line, extra_lines, 0.3) {
                budget.text(nearest.text.len())?;
                match kind {
                    ExtraLyricKind::Translated => line.translated = Some(nearest.text.clone()),
                    ExtraLyricKind::Roman => line.roman = Some(nearest.text.clone()),
                }
            }
            Ok(line)
        })
        .collect()
}

fn nearest_line<'a>(
    line: &LyricLine,
    candidates: &'a [LyricLine],
    max_distance: f64,
) -> Option<&'a LyricLine> {
    // Every parser returns sorted lines. Binary search avoids an O(lines²)
    // provider merge while retaining the first equal-time candidate.
    let split = candidates.partition_point(|candidate| candidate.time < line.time);
    let before = split.checked_sub(1).and_then(|index| candidates.get(index));
    let after = candidates.get(split);
    let nearest = match (before, after) {
        (Some(before), Some(after))
            if (before.time - line.time).abs() <= (after.time - line.time).abs() =>
        {
            before
        }
        (_, Some(after)) => after,
        (Some(before), None) => before,
        (None, None) => return None,
    };
    let first = candidates.partition_point(|candidate| candidate.time < nearest.time);
    candidates
        .get(first)
        .filter(|candidate| (candidate.time - line.time).abs() <= max_distance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn complete_order_preserves_priorities_and_appends_missing_formats_once() {
        assert_eq!(
            OnlineLyricFormat::complete_order(&[
                OnlineLyricFormat::Lrc,
                OnlineLyricFormat::Yrc,
                OnlineLyricFormat::Lrc,
            ]),
            vec![
                OnlineLyricFormat::Lrc,
                OnlineLyricFormat::Yrc,
                OnlineLyricFormat::Qrc,
                OnlineLyricFormat::Krc,
                OnlineLyricFormat::Ttml,
                OnlineLyricFormat::Lys,
                OnlineLyricFormat::Eslrc,
            ]
        );
    }

    #[test]
    fn parses_lrc_translation_and_roman_lines() {
        let payload = json!({
            "lrc": { "lyric": "[00:01.00]Hello\n[00:02.50]World" },
            "tlyric": { "lyric": "[00:01.00]你好\n[00:02.50]世界" },
            "romalrc": { "lyric": "[00:01.00]ni hao" }
        });

        let lines = read_lyric_lines_from_payload(&payload).unwrap();

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time, 1.0);
        assert_eq!(lines[0].text, "Hello");
        assert_eq!(lines[0].translated.as_deref(), Some("你好"));
        assert_eq!(lines[0].roman.as_deref(), Some("ni hao"));
    }

    #[test]
    fn prefers_yrc_words_over_plain_lrc() {
        let payload = json!({
            "yrc": { "lyric": "[1000,1000](1000,400,0)你(1400,600,0)好" },
            "lrc": { "lyric": "[00:01.00]fallback" },
            "ytlrc": { "lyric": "[00:01.00]hello" },
            "yromalrc": { "lyric": "[00:01.00]ni hao" }
        });

        let lines = read_lyric_lines_from_payload(&payload).unwrap();

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "你好");
        assert_eq!(lines[0].end_time, Some(2.0));
        assert_eq!(lines[0].translated.as_deref(), Some("hello"));
        assert_eq!(lines[0].roman.as_deref(), Some("ni hao"));
        assert_eq!(lines[0].words.as_ref().map(Vec::len), Some(2));
    }

    #[test]
    fn configured_order_selects_the_first_supported_payload_format() {
        let payload = json!({
            "yrc": { "lyric": "[1000,1000](1000,400,0)優(1400,600,0)先" },
            "lrc": { "lyric": "[00:01.00]plain" }
        });
        let parsed =
            read_lyric_payload(&payload, &[OnlineLyricFormat::Lrc, OnlineLyricFormat::Yrc])
                .unwrap();

        assert_eq!(parsed.format, Some(OnlineLyricFormat::Lrc));
        assert_eq!(parsed.lines[0].text, "plain");
        assert!(parsed.lines[0].words.is_none());
    }

    #[test]
    fn omitted_formats_are_appended_in_the_existing_default_order() {
        let payload = json!({
            "yrc": { "lyric": "[1000,1000](1000,400,0)你(1400,600,0)好" },
            "lrc": { "lyric": "[00:01.00]fallback" }
        });
        let parsed = read_lyric_payload(&payload, &[OnlineLyricFormat::Lrc]).unwrap();

        assert_eq!(parsed.format, Some(OnlineLyricFormat::Lrc));
        assert_eq!(parsed.lines[0].text, "fallback");
    }

    #[test]
    fn parses_qrc_word_timing() {
        let payload = json!({
            "klyric": { "lyric": "[1000,900]Hel(1000,300)lo(1300,600)" }
        });

        let lines = read_lyric_lines_from_payload(&payload).unwrap();

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello");
        assert_eq!(lines[0].words.as_ref().unwrap()[1].start_time, 1.3);
    }

    #[test]
    fn parses_qrc_sidecar_text() {
        let lines =
            read_lyric_lines_from_source("[1000,900]Hel(1000,300)lo(1300,600)", "qrc").unwrap();

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello");
        assert_eq!(lines[0].words.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn parses_ttml_paragraph_and_spans() {
        let payload = json!({
            "ttml": "<tt><body><p begin=\"00:01.000\" end=\"00:02.000\"><span begin=\"00:01.000\" end=\"00:01.400\">Hi</span><span begin=\"00:01.400\" end=\"00:02.000\">!</span></p></body></tt>"
        });

        let lines = read_lyric_lines_from_payload(&payload).unwrap();

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].time, 1.0);
        assert_eq!(lines[0].end_time, Some(2.0));
        assert_eq!(lines[0].text, "Hi!");
        assert_eq!(lines[0].words.as_ref().map(Vec::len), Some(2));
    }

    #[test]
    fn parses_ttml_translation_and_roman_roles_as_auxiliary_text() {
        let payload = json!({
            "ttml": "<tt><body><p begin=\"00:01.000\" end=\"00:02.000\"><span begin=\"00:01.000\" end=\"00:01.500\">Hello</span><span ttm:role=\"x-translation\">你好</span><span ttm:role=\"x-roman\">ni hao</span></p></body></tt>"
        });

        let lines = read_lyric_lines_from_payload(&payload).unwrap();

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello");
        assert_eq!(lines[0].translated.as_deref(), Some("你好"));
        assert_eq!(lines[0].roman.as_deref(), Some("ni hao"));
        assert_eq!(lines[0].words.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn reports_invalid_ttml_when_no_other_lyric_format_is_usable() {
        let error = read_lyric_lines_from_payload(&json!({
            "ttml": "<tt><body><p begin='1s'>unfinished</tt>"
        }))
        .unwrap_err();

        assert!(error.contains("TTML"));
    }

    #[test]
    fn uses_valid_lrc_when_ttml_candidate_is_invalid() {
        let lines = read_lyric_lines_from_payload(&json!({
            "ttml": "<tt><body><p begin='1s'>unfinished</tt>",
            "lrc": { "lyric": "[00:01.00]Fallback" }
        }))
        .unwrap();

        assert_eq!(lines[0].text, "Fallback");
    }

    #[test]
    fn ttml_budget_exhaustion_stops_provider_format_fallback() {
        let ttml = format!(
            "<tt><body><p begin=\"1s\">{}{}{}</p></body></tt>",
            "<span>".repeat(12),
            "lyric ".repeat(120_000),
            "</span>".repeat(12),
        );
        let error = read_lyric_lines_from_payload(&json!({
            "ttml": {"lyric": ttml},
            "lrc": {"lyric": "[00:01.00]fallback"},
        }))
        .unwrap_err();
        assert!(error.contains("cumulative text bytes"), "{error}");
    }

    #[test]
    fn parses_srt_sidecar_text() {
        let lines = read_lyric_lines_from_source(
            "1\n00:00:01,200 --> 00:00:03,400\n<i>Hello</i>\nworld\n",
            "srt",
        )
        .unwrap();

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].time, 1.2);
        assert_eq!(lines[0].end_time, Some(3.4));
        assert_eq!(lines[0].text, "Hello\nworld");
    }

    #[test]
    fn parses_ass_sidecar_text() {
        let lines = read_lyric_lines_from_source(
            "[Events]\nDialogue: 0,0:00:01.20,0:00:03.40,Default,,0,0,0,,{\\an8}Hello\\Nworld",
            "ass",
        )
        .unwrap();

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].time, 1.2);
        assert_eq!(lines[0].end_time, Some(3.4));
        assert_eq!(lines[0].text, "Hello\nworld");
    }

    #[test]
    fn parses_embedded_plain_text_as_displayable_lines() {
        let lines = read_embedded_lyric_lines("First line\n\n[by:tag]\nSecond line");

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time, 0.0);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[1].time, 5.0);
        assert_eq!(lines[1].text, "Second line");
    }
}

#[cfg(test)]
mod budget_tests {
    use super::budget::Limits;
    use super::*;

    fn limited(text: &str, source: &str, limits: Limits) -> Result<Vec<LyricLine>, String> {
        parse_source(text, source, &mut Budget::new(limits))
    }

    #[test]
    fn lrc_fanout_rejects_text_budget_before_copying_each_timestamp() {
        let text = "[00:01][00:02][00:03]abcdefgh";
        let limits = Limits {
            input: 128,
            lines: 8,
            text: 23,
            words: 8,
        };
        assert!(limited(text, "lrc", limits).unwrap_err().contains("text"));
        let lines = limited(text, "lrc", Limits { text: 24, ..limits }).unwrap();
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|line| line.text == "abcdefgh"));
    }

    #[test]
    fn all_formats_share_input_line_and_word_limits() {
        let limits = Limits {
            input: 1024,
            lines: 1,
            text: 1024,
            words: 1,
        };
        for (source, text) in [
            ("lrc", "[00:01]one\n[00:02]two"),
            ("embedded", "one\ntwo"),
            (
                "srt",
                "1\n00:00:01 --> 00:00:02\none\n\n2\n00:00:03 --> 00:00:04\ntwo",
            ),
            (
                "ass",
                "Dialogue: 0,0:00:01,0:00:02,D,,,,,,one\nDialogue: 0,0:00:03,0:00:04,D,,,,,,two",
            ),
            ("yrc", "[1000,1000](1000,500,0)one(1500,500,0)two"),
            ("qrc", "[1000,1000]one(1000,500)two(1500,500)"),
            ("krc", "[1000,1000]<0,500,0>one<500,500,0>two"),
            ("lys", "[0]one(1000,500)two(1500,500)"),
            ("eslrc", "[00:01]one[00:02]two[00:03]"),
            (
                "ttml",
                "<tt><p begin='1s'><span begin='1s' end='2s'>one</span><span begin='2s' end='3s'>two</span></p></tt>",
            ),
        ] {
            assert!(
                limited(text, source, limits).is_err(),
                "{source} did not enforce its budget"
            );
            assert!(
                limited(text, source, Limits { input: 1, ..limits })
                    .unwrap_err()
                    .contains("input")
            );
        }
    }

    #[test]
    fn optional_translation_never_leaves_partial_lines_on_budget_failure() {
        let main = "[00:01][00:01.1][00:01.2][00:01.3][00:01.4]x";
        let original = read_translated_lrc(main, None).unwrap();
        assert_eq!(original.len(), 5);
        let large = format!("[00:01]{}", "x".repeat(1_500_000));
        for extra in ["[title:missing]", large.as_str()] {
            assert_eq!(read_translated_lrc(main, Some(extra)).unwrap(), original);
        }
    }

    #[test]
    fn provider_translation_fanout_shares_the_same_text_budget() {
        let mut budget = Budget::new(Limits {
            input: 128,
            lines: 16,
            text: 12,
            words: 8,
        });
        let mut lines =
            parsers::parse_timed_lyric_text("[00:01][00:01.1][00:01.2]x", &mut budget).unwrap();
        let translation = parsers::parse_timed_lyric_text("[00:01]long", &mut budget).unwrap();
        assert!(merge_translated_lyric_lines(&mut lines, &translation, &mut budget).is_err());
    }

    #[test]
    fn nearest_translation_search_matches_linear_reference() {
        let candidates = read_embedded_lyric_lines(
            "[00:01]first\n[00:02]second\n[00:02]duplicate\n[00:04]fourth",
        );
        for time in [0.0, 1.0, 1.5, 2.0, 2.9, 3.0, 4.0, 6.0] {
            let line = LyricLine {
                time,
                ..candidates[0].clone()
            };
            let expected = candidates
                .iter()
                .min_by(|left, right| {
                    (left.time - time)
                        .abs()
                        .total_cmp(&(right.time - time).abs())
                })
                .filter(|candidate| (candidate.time - time).abs() <= 1.2);
            assert_eq!(nearest_line(&line, &candidates, 1.2), expected);
        }
    }

    #[test]
    fn detects_ncm_nolyric_and_instrumental_placeholder_lines_without_false_positives() {
        let nolyric = serde_json::json!({
            "nolyric": true,
            "lrc": { "lyric": "[99:00.00]纯音乐，请欣赏\n" }
        });
        let parsed = read_lyric_payload(&nolyric, &OnlineLyricFormat::DEFAULT_ORDER).unwrap();
        assert!(parsed.instrumental);
        assert!(parsed.lines.is_empty());

        let ncm_placeholder = serde_json::json!({
            "lrc": { "lyric": "[00:00.00]作曲 : 久石让\n[99:00.00]纯音乐，请欣赏\n" }
        });
        let parsed =
            read_lyric_payload(&ncm_placeholder, &OnlineLyricFormat::DEFAULT_ORDER).unwrap();
        assert!(parsed.instrumental);
        assert!(parsed.lines.is_empty());

        let qq_placeholder = read_embedded_lyric_lines(
            "[00:00.00]Summer - 久石让\n[00:00.00]曲：久石让\n[00:00.00]此歌曲为没有填词的纯音乐，请您欣赏",
        );
        assert!(is_instrumental_placeholder(&qq_placeholder));

        let real_song = read_embedded_lyric_lines(
            "[00:00.00]作词：Someone\n[00:05.00]纯音乐，请欣赏\n[00:10.00]真正的歌词开始了",
        );
        assert!(!is_instrumental_placeholder(&real_song));

        let credits_only =
            read_embedded_lyric_lines("[00:00.00]作词：Someone\n[00:01.00]作曲：Other");
        assert!(!is_instrumental_placeholder(&credits_only));
    }
}
