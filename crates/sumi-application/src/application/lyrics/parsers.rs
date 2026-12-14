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
        let words = normalize_timed_words(parse_yrc_words(body, budget)?);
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
        let words = normalize_timed_words(parse_qrc_words(body, budget)?);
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
        let words = normalize_timed_words(parse_qrc_words(&raw_line[close + 1..], budget)?);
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
        let mut words = Vec::new();
        for window in marks.windows(2) {
            let current = &window[0];
            let next = &window[1];
            let text = raw_line[current.end_index..next.start_index].trim();
            if text.is_empty() {
                continue;
            }
            budget.word(text.len())?;
            words.push(LyricWord {
                start_time: current.time,
                end_time: next.time,
                text: text.to_string(),
                roman: None,
                ruby: None,
            });
        }
        let words = normalize_timed_words(words);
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

fn parse_yrc_words(body: &str, budget: &mut Budget) -> Result<Vec<LyricWord>, String> {
    let mut words = Vec::new();
    let mut cursor = 0;
    while let Some(open_rel) = body[cursor..].find('(') {
        let open = cursor + open_rel;
        let Some(close_rel) = body[open + 1..].find(')') else {
            break;
        };
        let close = open + 1 + close_rel;
        let next_open = body[close + 1..]
            .find('(')
            .map(|index| close + 1 + index)
            .unwrap_or(body.len());
        if let Some((start_ms, duration_ms)) = parse_word_timing(&body[open + 1..close]) {
            let text = body[close + 1..next_open].trim();
            if !text.is_empty() {
                budget.word(text.len())?;
                words.push(LyricWord {
                    start_time: start_ms / 1000.0,
                    end_time: (start_ms + duration_ms) / 1000.0,
                    text: text.to_string(),
                    roman: None,
                    ruby: None,
                });
            }
        }
        cursor = next_open;
    }
    Ok(words)
}

fn parse_qrc_words(body: &str, budget: &mut Budget) -> Result<Vec<LyricWord>, String> {
    let mut words = Vec::new();
    let mut cursor = 0;
    while let Some(open_rel) = body[cursor..].find('(') {
        let open = cursor + open_rel;
        let Some(close_rel) = body[open + 1..].find(')') else {
            break;
        };
        let close = open + 1 + close_rel;
        let text = body[cursor..open].trim();
        if let Some((start_ms, duration_ms)) = parse_word_timing(&body[open + 1..close])
            && !text.is_empty()
        {
            budget.word(text.len())?;
            words.push(LyricWord {
                start_time: start_ms / 1000.0,
                end_time: (start_ms + duration_ms) / 1000.0,
                text: text.to_string(),
                roman: None,
                ruby: None,
            });
        }
        cursor = close + 1;
    }
    Ok(words)
}

fn parse_word_timing(raw: &str) -> Option<(f64, f64)> {
    let mut parts = raw.split(',');
    let start = parse_finite_float(parts.next()?)?;
    let duration = parse_finite_float(parts.next()?)?;
    (start.is_finite() && duration.is_finite()).then_some((start, duration))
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
}
