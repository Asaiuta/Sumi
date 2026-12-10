use crate::application::lyrics::LyricLine;

pub(super) fn lyric_time_offset(baseline: &[LyricLine], candidate: &[LyricLine]) -> Option<f64> {
    fn normalized(lines: &[LyricLine]) -> Option<(String, Vec<(usize, f64)>)> {
        let mut text = String::new();
        let mut character_count = 0;
        let mut starts = Vec::new();
        for line in lines {
            let start = character_count;
            for character in line.text.chars() {
                if character.is_alphanumeric() {
                    for folded in character.to_lowercase() {
                        text.push(folded);
                        character_count += 1;
                    }
                }
                if text.len() > 128 * 1024 {
                    return None;
                }
            }
            if character_count > start && line.time.is_finite() {
                starts.push((start, line.time));
            }
        }
        (!text.is_empty()).then_some((text, starts))
    }

    let (Some((baseline_text, baseline_starts)), Some((candidate_text, candidate_starts))) =
        (normalized(baseline), normalized(candidate))
    else {
        return None;
    };
    // SPlayer's verifier rejects short/ambiguous content, aligns matching
    // lyric anchors, and only corrects a consistent whole-lyric time shift.
    if baseline_text != candidate_text || baseline_text.chars().count() < 10 {
        return None;
    }

    let mut offsets = Vec::new();
    let mut candidate_index = 0;
    for (baseline_start, baseline_time) in baseline_starts {
        while candidate_index < candidate_starts.len()
            && candidate_starts[candidate_index].0 < baseline_start
        {
            candidate_index += 1;
        }
        if candidate_starts
            .get(candidate_index)
            .is_some_and(|(start, _)| *start == baseline_start)
        {
            offsets.push(candidate_starts[candidate_index].1 - baseline_time);
        }
    }
    if offsets.len() < 3 {
        return None;
    }
    offsets.sort_by(f64::total_cmp);
    let last = offsets.len() - 1;
    let spread = offsets[last * 80 / 100] - offsets[last * 20 / 100];
    if spread > 3.0 {
        return None;
    }
    let median = offsets[offsets.len() / 2];
    if median.abs() < 1.0 {
        return Some(0.0);
    }
    (median.abs() <= 10.0 && spread <= 1.0).then_some(median)
}

pub(super) fn lyrics_match(left: &[LyricLine], right: &[LyricLine]) -> bool {
    lyric_time_offset(left, right).is_some()
}

pub(super) fn shift_lyrics(lines: &mut [LyricLine], offset: f64) {
    fn shift(time: &mut f64, offset: f64) {
        *time = (*time + offset).max(0.0);
    }

    for line in lines {
        shift(&mut line.time, offset);
        if let Some(end_time) = &mut line.end_time {
            shift(end_time, offset);
        }
        if let Some(words) = &mut line.words {
            for word in words {
                shift(&mut word.start_time, offset);
                shift(&mut word.end_time, offset);
            }
        }
        for background in &mut line.background {
            shift(&mut background.time, offset);
            if let Some(end_time) = &mut background.end_time {
                shift(end_time, offset);
            }
            if let Some(words) = &mut background.words {
                for word in words {
                    shift(&mut word.start_time, offset);
                    shift(&mut word.end_time, offset);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{lyric_time_offset, shift_lyrics};
    use crate::application::lyrics::{LyricLine, LyricSubline, LyricWord};

    fn lines(times: [f64; 3]) -> Vec<LyricLine> {
        ["first lyric line", "second lyric line", "third lyric line"]
            .into_iter()
            .zip(times)
            .map(|(text, time)| LyricLine {
                time,
                end_time: Some(time + 2.0),
                text: text.into(),
                translated: None,
                roman: None,
                words: Some(vec![LyricWord {
                    start_time: time,
                    end_time: time + 1.0,
                    text: text.into(),
                    roman: None,
                    ruby: Some("ruby".into()),
                }]),
                speaker: None,
                background: vec![LyricSubline {
                    time: time + 0.25,
                    end_time: Some(time + 1.25),
                    text: "echo".into(),
                    speaker: None,
                    words: Some(vec![LyricWord {
                        start_time: time + 0.25,
                        end_time: time + 1.25,
                        text: "echo".into(),
                        roman: None,
                        ruby: None,
                    }]),
                }],
            })
            .collect()
    }

    #[test]
    fn accepts_a_consistent_small_offset_and_rejects_large_offset() {
        assert_eq!(
            lyric_time_offset(&lines([1.0, 5.0, 9.0]), &lines([4.0, 8.0, 12.0])),
            Some(3.0)
        );
        assert_eq!(
            lyric_time_offset(&lines([1.0, 5.0, 9.0]), &lines([13.0, 17.0, 21.0])),
            None
        );
    }

    #[test]
    fn applies_timestamp_correction_to_main_and_background_words() {
        let mut candidate = lines([4.0, 8.0, 12.0]);
        shift_lyrics(&mut candidate, -3.0);
        assert_eq!(candidate[0].time, 1.0);
        assert_eq!(candidate[0].words.as_ref().unwrap()[0].start_time, 1.0);
        assert_eq!(candidate[0].background[0].time, 1.25);
        assert_eq!(
            candidate[0].background[0].words.as_ref().unwrap()[0].start_time,
            1.25
        );
    }
}
