use super::LyricFormat;
use crate::application::lyrics::LyricLine;

fn stamp(time: f64) -> String {
    let ms = (time.max(0.) * 1000.).round() as u64;
    format!("{:02}:{:02}.{:03}", ms / 60000, ms / 1000 % 60, ms % 1000)
}
pub(super) fn lrc(lines: &[LyricLine], format: LyricFormat) -> String {
    let mut text = String::new();
    for line in lines {
        text.push_str(&format!("[{}]", stamp(line.time)));
        if let Some(words) = line
            .words
            .as_ref()
            .filter(|v| !v.is_empty() && format == LyricFormat::Word)
        {
            for word in words {
                text.push_str(&format!("<{}>{}", stamp(word.start_time), word.text));
            }
            if let Some(last) = words.last() {
                text.push_str(&format!("<{}>", stamp(last.end_time)));
            }
        } else {
            text.push_str(&line.text);
        }
        text.push('\n');
        for extra in [&line.translated, &line.roman].into_iter().flatten() {
            text.push_str(&format!("[{}]{}\n", stamp(line.time), extra));
        }
    }
    text
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
pub(super) fn ttml(lines: &[LyricLine]) -> String {
    use crate::application::lyrics::{LyricSubline, LyricWord};

    fn write_words(out: &mut String, words: Option<&[LyricWord]>, plain: &str) {
        let Some(words) = words.filter(|words| !words.is_empty()) else {
            out.push_str(&escape(plain));
            return;
        };
        for word in words {
            out.push_str(&format!(
                "<span begin=\"{:.3}s\" end=\"{:.3}s\">",
                word.start_time.max(0.),
                word.end_time.max(word.start_time),
            ));
            if let Some(ruby) = word.ruby.as_deref().filter(|text| !text.is_empty()) {
                out.push_str("<span tts:ruby=\"container\"><span tts:ruby=\"base\">");
                out.push_str(&escape(&word.text));
                out.push_str("</span><span tts:ruby=\"text\">");
                out.push_str(&escape(ruby));
                out.push_str("</span></span>");
            } else {
                out.push_str(&escape(&word.text));
            }
            if let Some(roman) = word.roman.as_deref().filter(|text| !text.is_empty()) {
                out.push_str(&format!(
                    "<span ttm:role=\"x-roman\">{}</span>",
                    escape(roman)
                ));
            }
            out.push_str("</span>");
        }
    }

    fn end_time(subline: &LyricSubline, next: Option<f64>, fallback: f64) -> f64 {
        subline
            .end_time
            .or(next)
            .unwrap_or(fallback)
            .max(subline.time)
    }

    let max_speaker = lines
        .iter()
        .flat_map(|line| {
            std::iter::once(line.speaker)
                .chain(line.background.iter().map(|subline| subline.speaker))
                .flatten()
        })
        .max();
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\" xmlns:tts=\"http://www.w3.org/ns/ttml#styling\" xmlns:xml=\"http://www.w3.org/XML/1998/namespace\">",
    );
    if let Some(max_speaker) = max_speaker {
        text.push_str("<head><metadata>");
        for speaker in 0..=max_speaker {
            text.push_str(&format!(
                "<ttm:agent type=\"person\" xml:id=\"v{speaker}\"/>"
            ));
        }
        text.push_str("</metadata></head>");
    }
    text.push_str("<body><div>\n");
    for (i, line) in lines.iter().enumerate() {
        let end = line
            .end_time
            .or_else(|| lines.get(i + 1).map(|l| l.time))
            .unwrap_or(line.time + 5.)
            .max(line.time);
        text.push_str(&format!(
            "<p begin=\"{:.3}s\" end=\"{end:.3}s\"",
            line.time.max(0.),
        ));
        if let Some(speaker) = line.speaker {
            text.push_str(&format!(" ttm:agent=\"v{speaker}\""));
        }
        text.push('>');
        write_words(&mut text, line.words.as_deref(), &line.text);
        for (role, extra) in [
            ("x-translation", &line.translated),
            ("x-roman", &line.roman),
        ] {
            if let Some(extra) = extra {
                text.push_str(&format!(
                    "<span ttm:role=\"{role}\">{}</span>",
                    escape(extra)
                ));
            }
        }
        for (background_index, background) in line.background.iter().enumerate() {
            let background_end = end_time(
                background,
                line.background
                    .get(background_index + 1)
                    .map(|next| next.time),
                end,
            );
            text.push_str(&format!(
                "<span ttm:role=\"x-bg\" begin=\"{:.3}s\" end=\"{background_end:.3}s\"",
                background.time.max(0.),
            ));
            if let Some(speaker) = background.speaker {
                text.push_str(&format!(" ttm:agent=\"v{speaker}\""));
            }
            text.push('>');
            write_words(&mut text, background.words.as_deref(), &background.text);
            text.push_str("</span>");
        }
        text.push_str("</p>\n");
    }
    text.push_str("</div></body></tt>\n");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_word_times_and_escapes_xml() {
        let lines = vec![LyricLine {
            time: 1.234,
            end_time: Some(2.),
            text: "<&".into(),
            translated: Some("译文".into()),
            roman: Some("roma".into()),
            words: Some(vec![crate::application::lyrics::LyricWord {
                start_time: 1.234,
                end_time: 2.,
                text: "<&".into(),
                roman: None,
                ruby: None,
            }]),
            speaker: Some(0),
            background: vec![crate::application::lyrics::LyricSubline {
                time: 1.5,
                end_time: Some(1.8),
                text: "echo".into(),
                speaker: Some(1),
                words: Some(vec![crate::application::lyrics::LyricWord {
                    start_time: 1.5,
                    end_time: 1.8,
                    text: "<echo>".into(),
                    roman: Some("eko".into()),
                    ruby: Some("エコー".into()),
                }]),
            }],
        }];
        assert!(lrc(&lines, LyricFormat::Word).contains("[00:01.234]<00:01.234><&<00:02.000>"));
        assert!(lrc(&lines, LyricFormat::Line).contains("[00:01.234]<&\n"));
        let xml = ttml(&lines);
        assert!(xml.contains("begin=\"1.234s\""));
        assert!(xml.contains("&lt;&amp;"));
        assert!(xml.contains("x-translation"));
        assert!(xml.contains("x-roman"));
        assert!(xml.contains("xml:id=\"v1\""));
        assert!(xml.contains("ttm:role=\"x-bg\""));
        assert!(xml.contains("tts:ruby=\"text\""));
        assert!(xml.contains("<span ttm:role=\"x-roman\">eko</span>"));
        let parsed =
            crate::application::lyrics::read_lyric_lines_from_source(&xml, "ttml").unwrap();
        assert_eq!(parsed[0].speaker, Some(0));
        assert_eq!(parsed[0].background[0].speaker, Some(1));
        let word = &parsed[0].background[0].words.as_ref().unwrap()[0];
        assert_eq!(word.ruby.as_deref(), Some("エコー"));
        assert_eq!(word.roman.as_deref(), Some("eko"));
    }
}
