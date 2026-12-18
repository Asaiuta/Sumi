//! Format-specific lyric parsers (LRC, SRT, ASS, YRC, QRC, LYS, ESLRC, TTML)
//! plus the timestamp, word-timing, and XML/text helpers they share.
//!
//! An invalid numeric field rejects its containing line or word while parsing
//! continues with the remaining lyric records.
//!
//! Parsers return bounded lyric lines or a budget error, with normalized timings (`sort_lines`
//! and `normalize_timed_words`); the umbrella [`super`] module merges translated
//! and romanized tracks on top.

use super::{LyricLine, LyricWord, budget::Budget};

pub(super) fn parse_timed_lyric_text(
    lyric: &str,
    budget: &mut Budget,
) -> Result<Vec<LyricLine>, String> {
    let mut lines = Vec::new();
    for raw_line in lyric.lines() {
        let mut times = Vec::new();
        let mut text = String::new();
        let mut cursor = 0;

        while let Some(open_rel) = raw_line[cursor..].find('[') {
            let open = cursor + open_rel;
            text.push_str(&raw_line[cursor..open]);
            let Some(close_rel) = raw_line[open + 1..].find(']') else {
                cursor = open;
                break;
            };
            let close = open + 1 + close_rel;
            if let Some(time) = parse_lrc_timestamp(&raw_line[open + 1..close]) {
                times.push(time);
            }
            cursor = close + 1;
        }
        text.push_str(&raw_line[cursor..]);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        budget.lines(times.len())?;
        budget.text(
            text.len()
                .checked_mul(times.len())
                .ok_or("Lyric text size overflow")?,
        )?;
        for time in times {
            lines.push(LyricLine {
                time,
                end_time: None,
                text: text.to_string(),
                translated: None,
                roman: None,
                words: None,
                speaker: None,
                background: Vec::new(),
            });
        }
    }
    Ok(sort_lines(lines))
}

pub(super) fn parse_srt_lyric_text(
    lyric: &str,
    budget: &mut Budget,
) -> Result<Vec<LyricLine>, String> {
    let normalized = lyric.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = Vec::new();

    for block in normalized.split("\n\n") {
        let mut block_lines = block.lines().map(str::trim).filter(|line| !line.is_empty());
        let first = block_lines.next();
        let timing = match first {
            Some(line) if line.contains("-->") => Some(line),
            Some(_) => block_lines.next().filter(|line| line.contains("-->")),
            None => None,
        };
        let Some(timing) = timing else {
            continue;
        };
        let Some((raw_start, raw_end)) = timing.split_once("-->") else {
            continue;
        };
        let Some(start_time) = parse_subtitle_timestamp(raw_start) else {
            continue;
        };
        let end_time = parse_subtitle_timestamp(raw_end.split_whitespace().next().unwrap_or(""));
        let text = block_lines
            .map(strip_subtitle_markup)
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let text = text.trim();
        if text.is_empty() {
            continue;
        }

        budget.lines(1)?;
        budget.text(text.len())?;
        lines.push(LyricLine {
            time: start_time,
            end_time,
            text: text.to_string(),
            translated: None,
            roman: None,
            words: None,
            speaker: None,
            background: Vec::new(),
        });
    }

    Ok(sort_lines(lines))
}

pub(super) fn parse_ass_lyric_text(
    lyric: &str,
    budget: &mut Budget,
) -> Result<Vec<LyricLine>, String> {
    let mut lines = Vec::new();

    for raw_line in lyric.lines() {
        let line = raw_line.trim();
        let Some(rest) = line
            .strip_prefix("Dialogue:")
            .or_else(|| line.strip_prefix("Comment:"))
        else {
            continue;
        };
        let fields = rest.splitn(10, ',').map(str::trim).collect::<Vec<_>>();
        if fields.len() < 10 {
            continue;
        }
        let Some(start_time) = parse_subtitle_timestamp(fields[1]) else {
            continue;
        };
        let end_time = parse_subtitle_timestamp(fields[2]);
        let text = strip_subtitle_markup(&fields[9].replace("\\N", "\n").replace("\\n", "\n"));
        let text = text.trim();
        if text.is_empty() {
            continue;
        }

        budget.lines(1)?;
        budget.text(text.len())?;
        lines.push(LyricLine {
            time: start_time,
            end_time,
            text: text.to_string(),
            translated: None,
            roman: None,
            words: None,
            speaker: None,
            background: Vec::new(),
        });
    }

    Ok(sort_lines(lines))
}

pub(super) fn parse_yrc_lyric_text(
    lyric: &str,
    budget: &mut Budget,
) -> Result<Vec<LyricLine>, String> {
    let mut lines = Vec::new();
    for raw_line in lyric.lines() {
        let Some((line_start_ms, line_duration_ms, body)) = parse_ms_pair_line(raw_line) else {
            continue;
        };
        let words = parse_yrc_words(body, budget)?;
        let text = join_words(&words, budget)?;
        if text.is_empty() {
            continue;
        }
        budget.lines(1)?;
        lines.push(LyricLine {
            time: line_start_ms / 1000.0,
            end_time: Some((line_start_ms + line_duration_ms) / 1000.0),
            text,
            translated: None,
            roman: None,
            words: Some(words),
            speaker: None,
            background: Vec::new(),
        });
    }
    Ok(sort_lines(lines))
}

pub(super) fn parse_qrc_lyric_text(
    lyric: &str,
    budget: &mut Budget,
) -> Result<Vec<LyricLine>, String> {
    let mut lines = Vec::new();
    for raw_line in lyric.lines() {
        let Some((line_start_ms, line_duration_ms, body)) = parse_ms_pair_line(raw_line) else {
            continue;
        };
        let words = parse_qrc_words(body, budget)?;
        let text = join_words(&words, budget)?;
        if text.is_empty() {
            continue;
        }
        budget.lines(1)?;
        lines.push(LyricLine {
            time: line_start_ms / 1000.0,
            end_time: Some((line_start_ms + line_duration_ms) / 1000.0),
            text,
            translated: None,
            roman: None,
            words: Some(words),
            speaker: None,
            background: Vec::new(),
        });
    }
    Ok(sort_lines(lines))
}

pub(super) fn parse_lys_lyric_text(
    lyric: &str,
    budget: &mut Budget,
) -> Result<Vec<LyricLine>, String> {
    let mut lines = Vec::new();
    for raw_line in lyric.lines() {
        let Some(close) = raw_line.find(']') else {
            continue;
        };
        if !raw_line.starts_with('[') || raw_line[1..close].parse::<u64>().is_err() {
            continue;
        }
        let words = parse_qrc_words(&raw_line[close + 1..], budget)?;
        let text = join_words(&words, budget)?;
        let Some(first_word) = words.first() else {
            continue;
        };
        let last_end = words.last().map(|word| word.end_time);
        if text.is_empty() {
            continue;
        }
        budget.lines(1)?;
        lines.push(LyricLine {
            time: first_word.start_time,
            end_time: last_end,
            text,
            translated: None,
            roman: None,
            words: Some(words),
            speaker: None,
            background: Vec::new(),
        });
    }
    Ok(sort_lines(lines))
}

pub(super) fn parse_eslrc_lyric_text(
    lyric: &str,
    budget: &mut Budget,
) -> Result<Vec<LyricLine>, String> {
    let mut lines = Vec::new();
    for raw_line in lyric.lines() {
        let marks = collect_lrc_marks(raw_line);
        if marks.len() < 2 {
            continue;
        }
        let mut words = TimedWordList::default();
        for window in marks.windows(2) {
            let current = &window[0];
            let next = &window[1];
            words.push(
                current.time,
                next.time,
                &raw_line[current.end_index..next.start_index],
                budget,
            )?;
        }
        let words = words.finish();
        let text = join_words(&words, budget)?;
        let (Some(first), Some(last)) = (words.first(), words.last()) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        budget.lines(1)?;
        lines.push(LyricLine {
            time: first.start_time,
            end_time: Some(last.end_time),
            text,
            translated: None,
            roman: None,
            words: Some(words),
            speaker: None,
            background: Vec::new(),
        });
    }
    Ok(sort_lines(lines))
}

fn parse_finite_float(raw: &str) -> Option<f64> {
    let value = match raw.parse::<f64>() {
        Ok(value) => value,
        Err(_) => return None,
    };
    value.is_finite().then_some(value)
}

fn parse_timestamp_fraction(raw_fraction: Option<&str>) -> Option<f64> {
    let Some(raw) = raw_fraction else {
        return Some(0.0);
    };
    if raw.is_empty() || raw.len() > 9 || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let scale = 10_f64.powi(raw.len() as i32);
    let value = parse_finite_float(raw)? / scale;
    value.is_finite().then_some(value)
}

pub(super) fn parse_clock_timestamp(raw_value: &str) -> Option<f64> {
    let text = raw_value.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(seconds) = text.strip_suffix('s').filter(|_| !text.contains(':')) {
        return parse_finite_float(seconds);
    }

    let parts = text.split(':').collect::<Vec<_>>();
    if parts.len() > 3 || parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    let seconds_part = parts.last()?;
    let (raw_seconds, raw_fraction) = seconds_part
        .split_once('.')
        .map_or((*seconds_part, None), |(seconds, fraction)| {
            (seconds, Some(fraction))
        });
    let seconds = parse_finite_float(raw_seconds)?;
    let minutes = match parts.len() {
        1 => 0.0,
        2 => parse_finite_float(parts[0])?,
        _ => parse_finite_float(parts[1])?,
    };
    let hours = if parts.len() == 3 {
        parse_finite_float(parts[0])?
    } else {
        0.0
    };
    let fraction = parse_timestamp_fraction(raw_fraction)?;
    [seconds, minutes, hours, fraction]
        .into_iter()
        .all(f64::is_finite)
        .then_some((hours * 60.0 + minutes) * 60.0 + seconds + fraction)
}

fn parse_lrc_timestamp(raw_value: &str) -> Option<f64> {
    let (raw_minutes, rest) = raw_value.split_once(':')?;
    let (raw_seconds, raw_fraction) = rest
        .split_once('.')
        .map_or((rest, None), |(seconds, fraction)| {
            (seconds, Some(fraction))
        });
    let minutes = parse_finite_float(raw_minutes)?;
    let seconds = parse_finite_float(raw_seconds)?;
    let fraction = parse_timestamp_fraction(raw_fraction)?;
    [minutes, seconds, fraction]
        .into_iter()
        .all(f64::is_finite)
        .then_some(minutes * 60.0 + seconds + fraction)
}

fn parse_subtitle_timestamp(raw_value: &str) -> Option<f64> {
    parse_clock_timestamp(&raw_value.trim().replace(',', "."))
}

fn strip_subtitle_markup(value: &str) -> String {
    let mut output = String::new();
    let mut in_override = false;
    let mut in_angle = false;

    for character in value.chars() {
        match character {
            '{' if !in_angle => in_override = true,
            '}' if in_override => in_override = false,
            '<' if !in_override => in_angle = true,
            '>' if in_angle => in_angle = false,
            _ if !in_override && !in_angle => output.push(character),
            _ => {}
        }
    }

    decode_xml_entities(&output)
}

pub(super) fn parse_ms_pair_line(raw_line: &str) -> Option<(f64, f64, &str)> {
    let close = raw_line.find(']')?;
    if !raw_line.starts_with('[') {
        return None;
    }
    let mut parts = raw_line[1..close].split(',');
    let start = parse_finite_float(parts.next()?)?;
    let duration = parse_finite_float(parts.next()?)?;
    (start.is_finite() && duration.is_finite()).then_some((start, duration, &raw_line[close + 1..]))
}

#[derive(Default)]
pub(super) struct TimedWordList {
    words: Vec<LyricWord>,
    pending_space: bool,
}

impl TimedWordList {
    pub(super) fn push(
        &mut self,
        start_time: f64,
        end_time: f64,
        raw_text: &str,
        budget: &mut Budget,
    ) -> Result<(), super::budget::BudgetExceeded> {
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            // A timed space separates adjacent words but has no visible highlight of its own.
            if !raw_text.is_empty() && !self.words.is_empty() {
                self.pending_space = true;
            }
            return Ok(());
        }
        let leading_space = raw_text.starts_with(char::is_whitespace);
        let trailing_space = raw_text.ends_with(char::is_whitespace);
        let mut text = collapse_whitespace(trimmed);
        if !self.words.is_empty() && (self.pending_space || leading_space) {
            text.insert(0, ' ');
        }
        self.pending_space = trailing_space;
        budget.word(text.len())?;
        self.words.push(LyricWord {
            start_time,
            end_time,
            text,
            roman: None,
            ruby: None,
        });
        Ok(())
    }

    pub(super) fn finish(self) -> Vec<LyricWord> {
        let mut words = normalize_timed_words(self.words);
        if let Some(first) = words.first_mut()
            && first.text.starts_with(' ')
        {
            first.text.remove(0);
        }
        words
    }
}

fn find_next_word_timing(body: &str, mut cursor: usize) -> Option<(usize, usize, f64, f64)> {
    while let Some(open_rel) = body[cursor..].find('(') {
        let open = cursor + open_rel;
        let close_rel = body[open + 1..].find(')')?;
        let close = open + 1 + close_rel;
        let inner = &body[open + 1..close];
        if let Some(nested_open) = inner.find('(') {
            cursor = open + 1 + nested_open;
            continue;
        }
        if let Some((start_ms, duration_ms)) = parse_word_timing(inner) {
            return Some((open, close, start_ms, duration_ms));
        }
        cursor = close + 1;
    }
    None
}

fn parse_yrc_words(body: &str, budget: &mut Budget) -> Result<Vec<LyricWord>, String> {
    let mut words = TimedWordList::default();
    let Some(mut current) = find_next_word_timing(body, 0) else {
        return Ok(Vec::new());
    };
    loop {
        let (_, close, start_ms, duration_ms) = current;
        let next = find_next_word_timing(body, close + 1);
        let text_end = next.map_or(body.len(), |(open, _, _, _)| open);
        words.push(
            start_ms / 1000.0,
            (start_ms + duration_ms) / 1000.0,
            &body[close + 1..text_end],
            budget,
        )?;
        match next {
            Some(tag) => current = tag,
            None => break,
        }
    }
    Ok(words.finish())
}

fn parse_qrc_words(body: &str, budget: &mut Budget) -> Result<Vec<LyricWord>, String> {
    let mut words = TimedWordList::default();
    let mut cursor = 0;
    while let Some((open, close, start_ms, duration_ms)) = find_next_word_timing(body, cursor) {
        words.push(
            start_ms / 1000.0,
            (start_ms + duration_ms) / 1000.0,
            &body[cursor..open],
            budget,
        )?;
        cursor = close + 1;
    }
    Ok(words.finish())
}

fn parse_word_timing(raw: &str) -> Option<(f64, f64)> {
    let mut parts = raw.split(',');
    let start = parse_finite_float(parts.next()?)?;
    let duration = parse_finite_float(parts.next()?)?;
    let valid_extra = parts
        .next()
        .is_none_or(|extra| parse_finite_float(extra).is_some())
        && parts.next().is_none();
    (valid_extra && start.is_finite() && duration.is_finite()).then_some((start, duration))
}

#[derive(Debug)]
struct LrcMark {
    start_index: usize,
    end_index: usize,
    time: f64,
}

fn collect_lrc_marks(raw_line: &str) -> Vec<LrcMark> {
    let mut marks = Vec::new();
    let mut cursor = 0;
    while let Some(open_rel) = raw_line[cursor..].find('[') {
        let open = cursor + open_rel;
        let Some(close_rel) = raw_line[open + 1..].find(']') else {
            break;
        };
        let close = open + 1 + close_rel;
        if let Some(time) = parse_lrc_timestamp(&raw_line[open + 1..close]) {
            marks.push(LrcMark {
                start_index: open,
                end_index: close + 1,
                time,
            });
        }
        cursor = close + 1;
    }
    marks
}

pub(super) fn normalize_timed_words(mut words: Vec<LyricWord>) -> Vec<LyricWord> {
    words.retain(|word| {
        word.start_time.is_finite()
            && word.end_time.is_finite()
            && word.end_time >= word.start_time
            && !word.text.trim().is_empty()
    });
    words.sort_by(|left, right| {
        left.start_time
            .partial_cmp(&right.start_time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    words
}

pub(super) fn join_words(
    words: &[LyricWord],
    budget: &mut Budget,
) -> Result<String, super::budget::BudgetExceeded> {
    use super::budget::BudgetExceeded;
    let bytes = words
        .iter()
        .try_fold(0usize, |bytes, word| bytes.checked_add(word.text.len()))
        .ok_or(BudgetExceeded("cumulative text bytes"))?;
    budget.text(
        bytes
            .checked_mul(2)
            .ok_or(BudgetExceeded("cumulative text bytes"))?,
    )?;
    Ok(collapse_whitespace(
        &words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<String>(),
    ))
}

pub(super) fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_xml_entities(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

pub(super) fn sort_lines(mut lines: Vec<LyricLine>) -> Vec<LyricLine> {
    lines.sort_by(|left, right| {
        left.time
            .partial_cmp(&right.time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    lines
}

#[cfg(test)]
mod tests {
    use super::parse_clock_timestamp;

    #[test]
    fn rejects_invalid_clock_components_instead_of_treating_them_as_zero() {
        assert_eq!(parse_clock_timestamp("1:bad"), None);
        assert_eq!(parse_clock_timestamp("bad:2:3"), None);
        assert_eq!(parse_clock_timestamp("1:2:3:4"), None);
        assert_eq!(parse_clock_timestamp("1:02.5"), Some(62.5));
    }

    #[test]
    fn timed_word_formats_preserve_english_word_spaces_and_parentheses() {
        let expected = "Because we are tiny in this world";
        let cases = [
            (
                "yrc-trailing",
                "yrc",
                "[1000,4000](1000,300,0)Be(1300,300,0)cause (1600,300,0)we (1900,300,0)are (2200,300,0)ti(2500,300,0)ny (2800,300,0)in (3100,300,0)this (3400,600,0)world ",
            ),
            (
                "yrc-standalone-space",
                "yrc",
                "[1000,4000](1000,600,0)Because(1600,0,0) (1600,300,0)we(1900,0,0) (1900,300,0)are(2200,300,0) tiny(2500,300,0) in(2800,300,0) this(3100,900,0) world",
            ),
            (
                "qrc",
                "qrc",
                "[1000,4000]Be(1000,300)cause (1300,300)we (1600,300)are (1900,300)tiny(2200,600) (2800,0)in (2800,300)this (3100,300)world(3400,600)",
            ),
            (
                "lys",
                "lys",
                "[0]Because (1000,600)we (1600,300)are (1900,300)tiny (2200,600)in (2800,300)this (3100,300)world(3400,600)",
            ),
            (
                "eslrc",
                "eslrc",
                "[00:01.00]Because [00:01.60]we [00:01.90]are [00:02.20]tiny [00:02.80]in [00:03.10]this [00:03.40]world[00:04.00]",
            ),
        ];

        for (name, format, input) in cases {
            let lines =
                crate::application::lyrics::read_lyric_lines_from_source(input, format).unwrap();
            assert_eq!(lines.len(), 1, "{name}");
            assert_eq!(lines[0].text, expected, "{name}");
            let joined: String = lines[0]
                .words
                .as_ref()
                .unwrap()
                .iter()
                .map(|word| word.text.as_str())
                .collect();
            assert_eq!(joined, expected, "{name}");
        }

        let with_parens_yrc = crate::application::lyrics::read_lyric_lines_from_source(
            "[1000,2000](1000,500,0)Because (1500,500,0)(oh) (2000,500,0)yeah",
            "yrc",
        )
        .unwrap();
        assert_eq!(with_parens_yrc[0].text, "Because (oh) yeah");

        let with_parens_qrc = crate::application::lyrics::read_lyric_lines_from_source(
            "[1000,2000]Because (1000,500)(oh) (1500,500)yeah(2000,500)",
            "qrc",
        )
        .unwrap();
        assert_eq!(with_parens_qrc[0].text, "Because (oh) yeah");
    }
}
