//! Bounded XML parsing shared by TTML display and local repository metadata.
use super::{LyricLine, LyricWord};
use quick_xml::{Reader, events::Event};

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

#[derive(Default, Debug)]
pub(crate) struct Metadata {
    pub title: String,
    pub artists: Vec<String>,
    pub ncm_ids: Vec<u64>,
}

pub(crate) fn metadata(text: &str) -> Result<Metadata, String> {
    if text.len() > MAX_BYTES {
        return Err(format!("TTML metadata exceeds the {MAX_BYTES}-byte limit"));
    }
    let mut reader = Reader::from_str(text);
    let mut result = Metadata::default();
    let mut depth = 0usize;
    loop {
        let event = reader
            .read_event()
            .map_err(|error| format!("Could not read TTML metadata event: {error}"))?;
        match &event {
            Event::Start(_) => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(format!(
                        "TTML metadata exceeds the {MAX_DEPTH}-element depth limit"
                    ));
                }
            }
            Event::End(_) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| "TTML metadata has an unmatched closing element".to_string())?;
            }
            Event::DocType(_) => return Err("TTML metadata cannot contain a document type".into()),
            Event::Eof => break,
            _ => {}
        }
        if let Event::Start(tag) | Event::Empty(tag) = event {
            if tag.local_name().as_ref() == b"body" {
                break;
            }
            if tag.local_name().as_ref() != b"meta" {
                continue;
            }
            let mut key = String::new();
            let mut value = String::new();
            for attribute in tag.attributes() {
                let attribute = attribute
                    .map_err(|error| format!("Could not read TTML metadata attribute: {error}"))?;
                let decoded = attribute
                    .decode_and_unescape_value(reader.decoder())
                    .map_err(|error| {
                        format!("Could not decode TTML metadata attribute: {error}")
                    })?;
                match attribute.key.as_ref() {
                    b"key" => key = decoded.into_owned(),
                    b"value" => value = decoded.into_owned(),
                    _ => {}
                }
            }
            if value.len() > 1024 {
                return Err("TTML metadata value exceeds the 1024-byte limit".into());
            }
            match key.as_str() {
                "musicName" if result.title.is_empty() => result.title = value,
                "artists" if result.artists.len() < 16 => result.artists.push(value),
                "ncmMusicId" if result.ncm_ids.len() < 16 => {
                    let id = value.parse::<u64>().map_err(|error| {
                        format!("TTML metadata has an invalid NCM song ID: {error}")
                    })?;
                    if id == 0 {
                        return Err("TTML metadata NCM song ID must be nonzero".into());
                    }
                    result.ncm_ids.push(id);
                }
                "artists" | "ncmMusicId" => {
                    return Err(
                        "TTML metadata contains too many artist or NCM song ID values".into(),
                    );
                }
                _ => {}
            }
        }
    }
    Ok(result)
}

#[derive(Default)]
struct Span {
    start: Option<f64>,
    end: Option<f64>,
    role: String,
    text: String,
    child_words: bool,
}

pub(super) fn parse(
    text: &str,
    budget: &mut super::budget::Budget,
) -> Result<Vec<LyricLine>, String> {
    use super::parsers::{
        collapse_whitespace, join_words, normalize_timed_words, parse_clock_timestamp, sort_lines,
    };
    if text.len() > MAX_BYTES {
        return Err(format!("TTML lyrics exceed the {MAX_BYTES}-byte limit"));
    }
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Span> = Vec::new();
    let mut paragraph = None;
    let mut skipped = None;
    let mut words = Vec::new();
    let mut translated = None;
    let mut roman = None;
    let mut lines = Vec::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|error| format!("Could not read TTML lyric event: {error}"))?;
        match event {
            Event::Start(tag) => {
                if stack.len() >= MAX_DEPTH {
                    return Err(format!(
                        "TTML lyrics exceed the {MAX_DEPTH}-element depth limit"
                    ));
                }
                let mut span = Span::default();
                for attribute in tag.attributes() {
                    let attribute = attribute
                        .map_err(|error| format!("Could not read TTML lyric attribute: {error}"))?;
                    let value = attribute
                        .decode_and_unescape_value(reader.decoder())
                        .map_err(|error| {
                            format!("Could not decode TTML lyric attribute: {error}")
                        })?;
                    match attribute.key.local_name().as_ref() {
                        b"begin" => {
                            span.start = Some(parse_clock_timestamp(&value).ok_or_else(|| {
                                "TTML lyric element has an invalid begin timestamp".to_string()
                            })?);
                        }
                        b"end" => {
                            span.end = Some(parse_clock_timestamp(&value).ok_or_else(|| {
                                "TTML lyric element has an invalid end timestamp".to_string()
                            })?);
                        }
                        b"role" => span.role = value.to_ascii_lowercase(),
                        _ => {}
                    }
                }
                let depth = stack.len();
                if span.role.split_whitespace().any(|role| role == "x-bg") && skipped.is_none() {
                    skipped = Some(depth);
                }
                if tag.local_name().as_ref() == b"p" && skipped.is_none() {
                    if paragraph.is_some() {
                        return Err("TTML lyrics contain nested paragraphs".into());
                    }
                    paragraph = Some(depth);
                    words.clear();
                    translated = None;
                    roman = None;
                }
                stack.push(span);
            }
            Event::Text(value) if paragraph.is_some() && skipped.is_none() => {
                let text = value
                    .unescape()
                    .map_err(|error| format!("Could not decode TTML lyric text: {error}"))?;
                budget.text(text.len())?;
                stack
                    .last_mut()
                    .ok_or_else(|| "TTML lyric text has no containing element".to_string())?
                    .text
                    .push_str(&text);
            }
            Event::CData(value) if paragraph.is_some() && skipped.is_none() => {
                let text = std::str::from_utf8(&value)
                    .map_err(|error| format!("TTML CDATA contains invalid UTF-8: {error}"))?;
                budget.text(text.len())?;
                stack
                    .last_mut()
                    .ok_or_else(|| "TTML CDATA has no containing element".to_string())?
                    .text
                    .push_str(text);
            }
            Event::Empty(tag)
                if tag.local_name().as_ref() == b"br"
                    && paragraph.is_some()
                    && skipped.is_none() =>
            {
                budget.text(1)?;
                stack
                    .last_mut()
                    .ok_or_else(|| "TTML line break has no containing element".to_string())?
                    .text
                    .push(' ');
            }
            Event::End(_) => {
                let span = stack.pop().ok_or_else(|| {
                    "TTML lyrics contain an unmatched closing element".to_string()
                })?;
                let depth = stack.len();
                if let Some(skip) = skipped {
                    if depth == skip {
                        skipped = None;
                    }
                    continue;
                }
                let Some(p) = paragraph else {
                    continue;
                };
                if depth == p {
                    let normalized = normalize_timed_words(std::mem::take(&mut words));
                    let text = if normalized.is_empty() {
                        budget.text(span.text.len())?;
                        collapse_whitespace(&span.text)
                    } else {
                        join_words(&normalized, budget)?
                    };
                    if let Some(time) = span.start.filter(|_| !text.is_empty()) {
                        budget.lines(1)?;
                        lines.push(LyricLine {
                            time,
                            end_time: span.end,
                            text,
                            translated: translated.take(),
                            roman: roman.take(),
                            words: (!normalized.is_empty()).then_some(normalized),
                        });
                    }
                    paragraph = None;
                } else if depth > p {
                    if is_translation(&span.role) {
                        budget.text(span.text.len())?;
                        translated = Some(collapse_whitespace(&span.text));
                    } else if is_roman(&span.role) {
                        budget.text(span.text.len())?;
                        roman = Some(collapse_whitespace(&span.text));
                    } else {
                        let auxiliary = stack[p + 1..]
                            .iter()
                            .any(|s| is_translation(&s.role) || is_roman(&s.role));
                        let timed = !auxiliary
                            && !span.child_words
                            && span.start.is_some()
                            && span.end.is_some();
                        if timed {
                            budget.word(span.text.len())?;
                            let text = collapse_whitespace(&span.text);
                            if !text.is_empty() {
                                words.push(LyricWord {
                                    start_time: span.start.ok_or_else(|| {
                                        "Timed TTML lyric word has no start time".to_string()
                                    })?,
                                    end_time: span.end.ok_or_else(|| {
                                        "Timed TTML lyric word has no end time".to_string()
                                    })?,
                                    text,
                                });
                            }
                        }
                        if let Some(parent) = stack.last_mut() {
                            budget.text(span.text.len())?;
                            parent.text.push_str(&span.text);
                            parent.child_words |= timed || span.child_words;
                        }
                    }
                }
            }
            Event::DocType(_) => return Err("TTML lyrics cannot contain a document type".into()),
            Event::Eof if stack.is_empty() => return Ok(sort_lines(lines)),
            Event::Eof => return Err("TTML lyrics ended with unclosed elements".into()),
            _ => {}
        }
    }
}

fn is_translation(role: &str) -> bool {
    role.split_whitespace()
        .any(|r| matches!(r, "x-translation" | "translation"))
}
fn is_roman(role: &str) -> bool {
    role.split_whitespace()
        .any(|r| matches!(r, "x-roman" | "x-romanization" | "roman" | "romanization"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(text: &str) -> Result<Vec<LyricLine>, String> {
        crate::application::lyrics::read_lyric_lines_from_source(text, "ttml")
    }
    #[test]
    fn nested_background_is_excluded_including_auxiliary_text() {
        let lines = parse(
            r#"<tt><body><p begin="1s" end="4s"><span begin="1s" end="2s">Main</span><span role="x-bg"><span begin="1s" end="2s">Background</span><span role="x-translation">Wrong</span></span><span role="x-translation"><span>Translation</span></span><span role="x-roman"><span>Roman</span></span></p></body></tt>"#,
        )
        .unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Main");
        assert_eq!(lines[0].translated.as_deref(), Some("Translation"));
        assert_eq!(lines[0].roman.as_deref(), Some("Roman"));
        assert_eq!(lines[0].words.as_ref().unwrap().len(), 1);
        let plain = parse(
            r#"<tt><p begin="1s">A<span role="x-bg">B<span>C</span></span>D &amp; E</p></tt>"#,
        )
        .unwrap();
        assert_eq!(plain[0].text, "AD & E");
    }
    #[test]
    fn rejects_invalid_or_unbounded_documents() {
        assert!(parse("<tt><p begin='1s'>broken</tt>").is_err());
        assert!(parse("<!DOCTYPE tt><tt><p begin='1s'>text</p></tt>").is_err());
        assert!(parse("<tt><p begin='invalid'>text</p></tt>").is_err());
        let deep = format!(
            "{}<p begin='1s'>text</p>{}",
            "<div>".repeat(65),
            "</div>".repeat(65)
        );
        assert!(parse(&deep).is_err());
        assert!(metadata(&deep).is_err());
    }
    #[test]
    fn metadata_handles_empty_and_paired_tags_and_entities() {
        let value = metadata(r#"<tt xmlns:amll="x"><head><amll:meta key="musicName" value="A &amp; B"></amll:meta><amll:meta key="artists" value="Singer"/><amll:meta key="ncmMusicId" value="123"/></head><body/></tt>"#).unwrap();
        assert_eq!(value.title, "A & B");
        assert_eq!(value.ncm_ids, vec![123]);
        assert_eq!(value.artists, vec!["Singer"]);
    }
}
