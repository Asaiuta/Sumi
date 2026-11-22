//! Bounded XML parsing shared by TTML display and local repository metadata.
use super::{LyricLine, LyricWord};
use quick_xml::{events::Event, Reader};

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

#[derive(Default, Debug)]
pub(crate) struct Metadata {
    pub title: String,
    pub artists: Vec<String>,
    pub ncm_ids: Vec<u64>,
}

pub(crate) fn metadata(text: &str) -> Option<Metadata> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let mut reader = Reader::from_str(text);
    let mut result = Metadata::default();
    let mut depth = 0usize;
    loop {
        let event = reader.read_event().ok()?;
        match &event {
            Event::Start(_) => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return None;
                }
            }
            Event::End(_) => {
                depth = depth.checked_sub(1)?;
            }
            Event::DocType(_) => return None,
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
                let attribute = attribute.ok()?;
                let decoded = attribute.decode_and_unescape_value(reader.decoder()).ok()?;
                match attribute.key.as_ref() {
                    b"key" => key = decoded.into_owned(),
                    b"value" => value = decoded.into_owned(),
                    _ => {}
                }
            }
            if value.len() > 1024 {
                return None;
            }
            match key.as_str() {
                "musicName" if result.title.is_empty() => result.title = value,
                "artists" if result.artists.len() < 16 => result.artists.push(value),
                "ncmMusicId" if result.ncm_ids.len() < 16 => {
                    let id = value.parse::<u64>().ok().filter(|id| *id != 0)?;
                    result.ncm_ids.push(id);
                }
                "artists" | "ncmMusicId" => return None,
                _ => {}
            }
        }
    }
    Some(result)
}

#[derive(Default)]
struct Span {
    start: Option<f64>,
    end: Option<f64>,
    role: String,
    text: String,
    child_words: bool,
}

pub(super) fn parse(text: &str) -> Vec<LyricLine> {
    parse_checked(text).unwrap_or_default()
}

fn parse_checked(text: &str) -> Option<Vec<LyricLine>> {
    use super::parsers::{
        collapse_whitespace, join_words, normalize_timed_words, parse_clock_timestamp, sort_lines,
    };
    if text.len() > MAX_BYTES {
        return None;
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
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                if stack.len() >= MAX_DEPTH {
                    return None;
                }
                let mut span = Span::default();
                for attribute in tag.attributes() {
                    let attribute = attribute.ok()?;
                    let value = attribute.decode_and_unescape_value(reader.decoder()).ok()?;
                    match attribute.key.local_name().as_ref() {
                        b"begin" => span.start = parse_clock_timestamp(&value),
                        b"end" => span.end = parse_clock_timestamp(&value),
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
                        return None;
                    }
                    paragraph = Some(depth);
                    words.clear();
                    translated = None;
                    roman = None;
                }
                stack.push(span);
            }
            Event::Text(value) if paragraph.is_some() && skipped.is_none() => {
                stack.last_mut()?.text.push_str(&value.unescape().ok()?);
            }
            Event::CData(value) if paragraph.is_some() && skipped.is_none() => {
                stack
                    .last_mut()?
                    .text
                    .push_str(std::str::from_utf8(&value).ok()?);
            }
            Event::Empty(tag)
                if tag.local_name().as_ref() == b"br"
                    && paragraph.is_some()
                    && skipped.is_none() =>
            {
                stack.last_mut()?.text.push(' ');
            }
            Event::End(_) => {
                let span = stack.pop()?;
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
                        collapse_whitespace(&span.text)
                    } else {
                        join_words(&normalized)
                    };
                    if let Some(time) = span.start.filter(|_| !text.is_empty()) {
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
                        translated = Some(collapse_whitespace(&span.text));
                    } else if is_roman(&span.role) {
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
                            let text = collapse_whitespace(&span.text);
                            if !text.is_empty() {
                                words.push(LyricWord {
                                    start_time: span.start?,
                                    end_time: span.end?,
                                    text,
                                });
                            }
                        }
                        if let Some(parent) = stack.last_mut() {
                            parent.text.push_str(&span.text);
                            parent.child_words |= timed || span.child_words;
                        }
                    }
                }
            }
            Event::DocType(_) => return None,
            Event::Eof => return stack.is_empty().then(|| sort_lines(lines)),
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
    #[test]
    fn nested_background_is_excluded_including_auxiliary_text() {
        let lines = parse(
            r#"<tt><body><p begin="1s" end="4s"><span begin="1s" end="2s">Main</span><span role="x-bg"><span begin="1s" end="2s">Background</span><span role="x-translation">Wrong</span></span><span role="x-translation"><span>Translation</span></span><span role="x-roman"><span>Roman</span></span></p></body></tt>"#,
        );
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Main");
        assert_eq!(lines[0].translated.as_deref(), Some("Translation"));
        assert_eq!(lines[0].roman.as_deref(), Some("Roman"));
        assert_eq!(lines[0].words.as_ref().unwrap().len(), 1);
        let plain = parse(
            r#"<tt><p begin="1s">A<span role="x-bg">B<span>C</span></span>D &amp; E</p></tt>"#,
        );
        assert_eq!(plain[0].text, "AD & E");
    }
    #[test]
    fn rejects_invalid_or_unbounded_documents() {
        assert!(parse("<tt><p begin='1s'>broken</tt>").is_empty());
        assert!(parse("<!DOCTYPE tt><tt><p begin='1s'>text</p></tt>").is_empty());
        let deep = format!(
            "{}<p begin='1s'>text</p>{}",
            "<div>".repeat(65),
            "</div>".repeat(65)
        );
        assert!(parse(&deep).is_empty());
        assert!(metadata(&deep).is_none());
    }
    #[test]
    fn metadata_handles_empty_and_paired_tags_and_entities() {
        let value = metadata(r#"<tt xmlns:amll="x"><head><amll:meta key="musicName" value="A &amp; B"></amll:meta><amll:meta key="artists" value="Singer"/><amll:meta key="ncmMusicId" value="123"/></head><body/></tt>"#).unwrap();
        assert_eq!(value.title, "A & B");
        assert_eq!(value.ncm_ids, vec![123]);
        assert_eq!(value.artists, vec!["Singer"]);
    }
}
