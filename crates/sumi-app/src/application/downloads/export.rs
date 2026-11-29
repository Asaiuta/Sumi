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
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\"><body><div>\n",
    );
    for (i, line) in lines.iter().enumerate() {
        let end = line
            .end_time
            .or_else(|| lines.get(i + 1).map(|l| l.time))
            .unwrap_or(line.time + 5.)
            .max(line.time);
        text.push_str(&format!(
            "<p begin=\"{:.3}s\" end=\"{:.3}s\">",
            line.time.max(0.),
            end
        ));
        if let Some(words) = line.words.as_ref().filter(|v| !v.is_empty()) {
            for word in words {
                text.push_str(&format!(
                    "<span begin=\"{:.3}s\" end=\"{:.3}s\">{}</span>",
                    word.start_time.max(0.),
                    word.end_time.max(word.start_time),
                    escape(&word.text)
                ));
            }
        } else {
            text.push_str(&escape(&line.text));
        }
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
            }]),
        }];
        assert!(lrc(&lines, LyricFormat::Word).contains("[00:01.234]<00:01.234><&<00:02.000>"));
        assert!(lrc(&lines, LyricFormat::Line).contains("[00:01.234]<&\n"));
        let xml = ttml(&lines);
        assert!(xml.contains("begin=\"1.234s\""));
        assert!(xml.contains("&lt;&amp;"));
        assert!(xml.contains("x-translation"));
        assert!(xml.contains("x-roman"));
    }
}
