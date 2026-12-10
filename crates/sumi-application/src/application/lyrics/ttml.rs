//! Bounded XML parsing shared by TTML display and local repository metadata.
use super::budget::{Budget, BudgetExceeded};
use super::parsers::collapse_whitespace;
use super::{LyricLine, LyricSubline, LyricWord};
use quick_xml::{Reader, XmlVersion, events::Event};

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
                    .decoded_and_normalized_value(XmlVersion::Explicit1_0, reader.decoder())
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
    follows_space: bool,
    child_words: bool,
    speaker: Option<u8>,
    ruby_kind: String,
    ruby: Option<String>,
    word_roman: Option<String>,
}

pub(super) enum ParseError {
    Invalid(String),
    Budget(BudgetExceeded),
}

impl From<&str> for ParseError {
    fn from(message: &str) -> Self {
        Self::Invalid(message.to_owned())
    }
}

impl From<String> for ParseError {
    fn from(message: String) -> Self {
        Self::Invalid(message)
    }
}

impl From<BudgetExceeded> for ParseError {
    fn from(error: BudgetExceeded) -> Self {
        Self::Budget(error)
    }
}

impl From<ParseError> for String {
    fn from(error: ParseError) -> Self {
        match error {
            ParseError::Invalid(message) => message,
            ParseError::Budget(error) => error.into(),
        }
    }
}

pub(super) fn parse(text: &str, budget: &mut Budget) -> Result<Vec<LyricLine>, ParseError> {
    use super::parsers::{join_words, parse_clock_timestamp, sort_lines};
    if text.len() > MAX_BYTES {
        return Err(BudgetExceeded("input bytes").into());
    }
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Span> = Vec::new();
    let mut paragraph = None;
    let mut background_depth = None;
    let mut words = Vec::new();
    let mut background_words = Vec::new();
    let mut backgrounds = Vec::new();
    let mut translated = None;
    let mut roman = None;
    let mut line_speaker = None;
    let mut agent_ids = Vec::<String>::new();
    let mut lines = Vec::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|error| format!("Could not read TTML lyric event: {error}"))?;
        match event {
            Event::Start(tag) => {
                if stack.len() >= MAX_DEPTH {
                    return Err(BudgetExceeded("TTML element depth").into());
                }
                let is_agent = tag.local_name().as_ref() == b"agent";
                let mut agent_id = None;
                let mut speaker_id = None;
                let mut span = Span {
                    follows_space: stack.last().is_some_and(|parent| {
                        parent
                            .text
                            .chars()
                            .next_back()
                            .map_or(parent.follows_space, char::is_whitespace)
                    }),
                    ..Span::default()
                };
                for attribute in tag.attributes() {
                    let attribute = attribute
                        .map_err(|error| format!("Could not read TTML lyric attribute: {error}"))?;
                    let value = attribute
                        .decoded_and_normalized_value(XmlVersion::Explicit1_0, reader.decoder())
                        .map_err(|error| {
                            format!("Could not decode TTML lyric attribute: {error}")
                        })?;
                    match attribute.key.local_name().as_ref() {
                        b"id" if is_agent => agent_id = Some(value.into_owned()),
                        b"agent" => speaker_id = Some(value.into_owned()),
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
                        b"ruby" => span.ruby_kind = value.to_ascii_lowercase(),
                        _ => {}
                    }
                }
                if let Some(id) = agent_id {
                    register_agent(&mut agent_ids, id)?;
                }
                if let Some(id) = speaker_id {
                    if !agent_ids.contains(&id) {
                        register_agent(&mut agent_ids, id.clone())?;
                    }
                    span.speaker = agent_ids
                        .iter()
                        .position(|known| known == &id)
                        .map(|i| i as u8);
                }
                let depth = stack.len();
                if paragraph.is_some() && span.role.split_whitespace().any(|role| role == "x-bg") {
                    if background_depth.replace(depth).is_some() {
                        return Err("TTML lyrics contain nested background vocal spans".into());
                    }
                    background_words.clear();
                    span.follows_space = false;
                }
                if tag.local_name().as_ref() == b"p" {
                    if paragraph.is_some() {
                        return Err("TTML lyrics contain nested paragraphs".into());
                    }
                    paragraph = Some(depth);
                    words.clear();
                    backgrounds.clear();
                    translated = None;
                    roman = None;
                    line_speaker = span.speaker;
                }
                stack.push(span);
            }
            Event::Text(value) if paragraph.is_some() => {
                let text = value
                    .xml_content(XmlVersion::Explicit1_0)
                    .map_err(|error| format!("Could not decode TTML lyric text: {error}"))?
                    .into_owned();
                budget.text(text.len())?;
                stack
                    .last_mut()
                    .ok_or_else(|| "TTML lyric text has no containing element".to_string())?
                    .text
                    .push_str(&text);
            }
            Event::GeneralRef(reference) if paragraph.is_some() => {
                let name = reference
                    .decode()
                    .map_err(|error| format!("Could not decode TTML entity reference: {error}"))?;
                let reference = format!("&{name};");
                let text = quick_xml::escape::unescape(&reference)
                    .map_err(|error| format!("Could not unescape TTML entity reference: {error}"))?
                    .into_owned();
                budget.text(text.len())?;
                stack
                    .last_mut()
                    .ok_or_else(|| "TTML entity reference has no containing element".to_string())?
                    .text
                    .push_str(&text);
            }
            Event::CData(value) if paragraph.is_some() => {
                let text = std::str::from_utf8(&value)
                    .map_err(|error| format!("TTML CDATA contains invalid UTF-8: {error}"))?;
                budget.text(text.len())?;
                stack
                    .last_mut()
                    .ok_or_else(|| "TTML CDATA has no containing element".to_string())?
                    .text
                    .push_str(text);
            }
            Event::Empty(tag) if tag.local_name().as_ref() == b"agent" => {
                for attribute in tag.attributes() {
                    let attribute = attribute
                        .map_err(|error| format!("Could not read TTML agent attribute: {error}"))?;
                    if attribute.key.local_name().as_ref() == b"id" {
                        let value = attribute
                            .decoded_and_normalized_value(XmlVersion::Explicit1_0, reader.decoder())
                            .map_err(|error| format!("Could not decode TTML agent id: {error}"))?;
                        register_agent(&mut agent_ids, value.into_owned())?;
                    }
                }
            }
            Event::Empty(tag) if tag.local_name().as_ref() == b"br" && paragraph.is_some() => {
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
                let Some(p) = paragraph else {
                    continue;
                };
                if span.ruby_kind == "text" {
                    budget.text(span.text.len())?;
                    if let Some(parent) = stack.last_mut() {
                        parent.ruby = Some(collapse_whitespace(&span.text));
                    }
                    continue;
                }
                if is_roman(&span.role)
                    && annotate_timed_word(&mut stack, p, collapse_whitespace(&span.text))
                {
                    budget.text(span.text.len())?;
                    continue;
                }
                if let Some(bg) = background_depth {
                    if depth == bg {
                        let normalized = finish_words(std::mem::take(&mut background_words));
                        let text = if normalized.is_empty() {
                            budget.text(span.text.len())?;
                            collapse_whitespace(&span.text)
                        } else {
                            join_words(&normalized, budget)?
                        };
                        if !text.is_empty() {
                            let parent = stack.get(p).ok_or_else(|| {
                                "TTML background vocal has no containing paragraph".to_string()
                            })?;
                            let time = span
                                .start
                                .or_else(|| normalized.first().map(|word| word.start_time))
                                .or(parent.start)
                                .unwrap_or(0.);
                            let end_time = span
                                .end
                                .or_else(|| normalized.last().map(|word| word.end_time))
                                .or(parent.end);
                            budget.lines(1)?;
                            backgrounds.push(LyricSubline {
                                time,
                                end_time,
                                text,
                                speaker: span.speaker.or(line_speaker),
                                words: (!normalized.is_empty()).then_some(normalized),
                            });
                        }
                        background_depth = None;
                        continue;
                    }
                    if depth > bg {
                        if !is_translation(&span.role) && !is_roman(&span.role) {
                            finish_span(span, &mut stack, bg, &mut background_words, budget)?;
                        }
                        continue;
                    }
                }
                if depth == p {
                    let normalized = finish_words(std::mem::take(&mut words));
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
                            speaker: line_speaker,
                            background: std::mem::take(&mut backgrounds),
                        });
                    }
                    paragraph = None;
                    line_speaker = None;
                } else if depth > p {
                    if is_translation(&span.role) {
                        budget.text(span.text.len())?;
                        translated = Some(collapse_whitespace(&span.text));
                    } else if is_roman(&span.role) {
                        budget.text(span.text.len())?;
                        roman = Some(collapse_whitespace(&span.text));
                    } else {
                        finish_span(span, &mut stack, p, &mut words, budget)?;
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

fn finish_words(words: Vec<LyricWord>) -> Vec<LyricWord> {
    let mut words = super::parsers::normalize_timed_words(words);
    if let Some(first) = words.first_mut()
        && first.text.starts_with(' ')
    {
        first.text.remove(0);
    }
    words
}

fn finish_span(
    mut span: Span,
    stack: &mut [Span],
    track_depth: usize,
    words: &mut Vec<LyricWord>,
    budget: &mut Budget,
) -> Result<(), BudgetExceeded> {
    let auxiliary = stack[track_depth + 1..]
        .iter()
        .any(|span| is_translation(&span.role) || is_roman(&span.role));
    let timing = span
        .start
        .zip(span.end)
        .filter(|_| !auxiliary && !span.child_words);
    if let Some((start_time, end_time)) = timing {
        budget.word(span.text.len())?;
        let mut text = collapse_whitespace(&span.text);
        if !text.is_empty() {
            // Keep one source separator at the start of the next word so text
            // and the concatenated timed spans use the same UTF-8 offsets.
            if !words.is_empty()
                && (span.follows_space || span.text.starts_with(char::is_whitespace))
            {
                budget.text(1)?;
                text.insert(0, ' ');
            }
            words.push(LyricWord {
                start_time,
                end_time,
                text,
                roman: span.word_roman.take(),
                ruby: span.ruby.take(),
            });
        }
    }
    if let Some(parent) = stack.last_mut() {
        budget.text(span.text.len())?;
        parent.text.push_str(&span.text);
        if span.ruby_kind == "container" && span.ruby.is_some() {
            parent.ruby = span.ruby;
        }
        parent.child_words |= timing.is_some() || span.child_words;
    }
    Ok(())
}

fn annotate_timed_word(stack: &mut [Span], paragraph: usize, roman: String) -> bool {
    if roman.is_empty() {
        return true;
    }
    let Some(word) = stack[paragraph.saturating_add(1)..]
        .iter_mut()
        .rev()
        .find(|span| span.start.is_some() && span.end.is_some())
    else {
        return false;
    };
    word.word_roman = Some(roman);
    true
}

fn register_agent(agents: &mut Vec<String>, id: String) -> Result<(), String> {
    if id.is_empty() || id.len() > 128 {
        return Err("TTML agent id must contain 1 to 128 bytes".into());
    }
    if !agents.contains(&id) {
        if agents.len() >= super::MAX_LYRIC_AGENTS as usize {
            return Err(format!(
                "TTML lyrics contain more than {} agents",
                super::MAX_LYRIC_AGENTS
            ));
        }
        agents.push(id);
    }
    Ok(())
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
    fn background_vocals_and_agent_order_are_preserved_separately() {
        let lines = parse(
            r#"<tt xmlns:ttm="urn:ttm"><head><ttm:agent xml:id="lead"/><ttm:agent xml:id="duet"/></head><body><p begin="1s" end="4s" ttm:agent="duet"><span begin="1s" end="2s">Main</span><span role="x-bg" begin="2s" end="3s"><span begin="2s" end="3s">Echo</span></span></p></body></tt>"#,
        )
        .unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Main");
        assert_eq!(lines[0].speaker, Some(1));
        assert_eq!(lines[0].background.len(), 1);
        assert_eq!(lines[0].background[0].text, "Echo");
        assert_eq!(lines[0].background[0].time, 2.);
        assert_eq!(lines[0].background[0].speaker, Some(1));
        assert_eq!(
            lines[0].background[0].words.as_ref().unwrap()[0].text,
            "Echo"
        );
    }

    #[test]
    fn timed_words_keep_ruby_and_word_romanization_out_of_the_sung_text() {
        let lines = parse(
            r#"<tt xmlns:tts="urn:tts"><body><p begin="1s" end="3s"><span begin="1s" end="3s"><span tts:ruby="container"><span tts:ruby="base">漢字</span><span tts:ruby="text">かんじ</span></span><span role="x-roman">kanji</span></span></p></body></tt>"#,
        )
        .unwrap();
        assert_eq!(lines[0].text, "漢字");
        let word = &lines[0].words.as_ref().unwrap()[0];
        assert_eq!(word.text, "漢字");
        assert_eq!(word.ruby.as_deref(), Some("かんじ"));
        assert_eq!(word.roman.as_deref(), Some("kanji"));
    }

    #[test]
    fn ttml_timed_main_and_background_preserve_source_word_separators() {
        let lines = parse(concat!(
            r#"<tt><body><p begin="1s" end="5s">"#,
            r#"<span begin="1s" end="2s">Hello </span><span><span begin="2s" end="3s">world</span></span>"#,
            r#"<span begin="3s" end="4s">!</span>"#,
            r#"<span role="x-bg"><span begin="2s" end="3s">Sing</span> <span begin="3s" end="4s">along</span></span>"#,
            "</p></body></tt>",
        )).unwrap();
        let main = &lines[0];
        let background = &main.background[0];
        for (text, words, expected) in [
            (&main.text, &main.words, "Hello world!"),
            (&background.text, &background.words, "Sing along"),
        ] {
            let joined: String = words
                .as_ref()
                .unwrap()
                .iter()
                .map(|word| word.text.as_str())
                .collect();
            assert_eq!(text, expected);
            assert_eq!(joined, expected);
        }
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
