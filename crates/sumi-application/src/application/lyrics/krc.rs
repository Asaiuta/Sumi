//! Kugou KRC lyrics use a masked zlib stream and line-relative word times.
use super::{
    LyricLine, LyricWord, MAX_LYRIC_INPUT_BYTES,
    budget::Budget,
    parsers::{join_words, normalize_timed_words, parse_ms_pair_line, sort_lines},
};
use flate2::{Decompress, FlushDecompress, Status};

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

pub(super) fn parse(text: &str, budget: &mut Budget) -> Result<Vec<LyricLine>, String> {
    let mut lines = Vec::new();
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let Some((start, duration, body)) = parse_ms_pair_line(raw.trim()) else {
            continue;
        };
        let end = start + duration;
        if start < 0.0 || !end.is_finite() || end <= start {
            continue;
        }
        let mut words: Vec<LyricWord> = Vec::new();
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
            // A timed space separates adjacent words but has no visible highlight of its own.
            if word.trim().is_empty() {
                if let Some(previous) = words.last_mut()
                    && !previous.text.ends_with(char::is_whitespace)
                {
                    budget.text(1)?;
                    previous.text.push(' ');
                }
                continue;
            }
            budget.word(word.len())?;
            words.push(LyricWord {
                start_time: (start + offset) / 1000.0,
                end_time: (start + offset + length).min(end) / 1000.0,
                text: word.to_owned(),
                roman: None,
                ruby: None,
            });
        }
        if words.is_empty() {
            continue;
        }
        budget.lines(1)?;
        let words = normalize_timed_words(words);
        lines.push(LyricLine {
            time: start / 1000.0,
            end_time: Some(end / 1000.0),
            text: join_words(&words, budget)?,
            translated: None,
            roman: None,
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
}
