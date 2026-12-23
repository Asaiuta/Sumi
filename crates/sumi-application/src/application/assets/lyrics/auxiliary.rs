//! Align missing translation and romanization tracks without replacing an existing track.
use super::LyricLine;
use crate::application::lyrics::validate_with_auxiliary;
use std::sync::Arc;

const OFFSET_WINDOW: f64 = 10.0;
const MATCH_WINDOW: f64 = 1.2;
const MAX_LCS_LEN: usize = 128;

// Shared across both passes and every donor for this winner. Charge for visiting
// candidates even when they are already occupied or share a timestamp.
struct Work<'a>(usize, &'a dyn Fn() -> bool);

impl Work<'_> {
    fn spend(&mut self, cost: usize) -> Option<()> {
        let previous = self.0;
        self.0 = self.0.saturating_sub(cost);
        if previous / 65536 != self.0 / 65536 && (self.1)() {
            self.0 = 0;
        }
        (self.0 != 0).then_some(())
    }
}

struct Row {
    index: usize,
    time: f64,
    text: String,
    len: usize,
}

impl Row {
    fn matches(&self, other: &Row, work: &mut Work) -> Option<bool> {
        let (a, b) = (&self.text, &other.text);
        work.spend(a.len() + b.len())?;
        if a.is_empty() || b.is_empty() {
            return Some(false);
        }
        if a == b {
            return Some(true);
        }
        let min = self.len.min(other.len);
        let max = self.len.max(other.len);
        if min < 4 {
            return Some(false);
        }
        if a.contains(b) || b.contains(a) {
            return Some(true);
        }
        if max > MAX_LCS_LEN || min * 2 < max {
            return Some(false);
        }
        work.spend(self.len * other.len)?;
        // One fixed row of LCS cells. Each cell is at most MAX_LCS_LEN.
        let mut lengths = [0u8; MAX_LCS_LEN + 1];
        for left in a.chars() {
            let mut diagonal = 0;
            for (j, right) in b.chars().enumerate() {
                let above = lengths[j + 1];
                lengths[j + 1] = if left == right {
                    diagonal + 1
                } else {
                    above.max(lengths[j])
                };
                diagonal = above;
            }
        }
        Some(usize::from(lengths[other.len]) * 10 >= max * 6)
    }
}

struct Timeline(Vec<Row>);

impl Timeline {
    fn new(lines: &[LyricLine]) -> Self {
        let mut rows: Vec<_> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.time.is_finite())
            .map(|(index, line)| {
                let text = super::matching::normalize_line_text(&line.text);
                Row {
                    index,
                    time: line.time,
                    len: text.chars().count(),
                    text,
                }
            })
            .collect();
        rows.sort_by(|a, b| a.time.total_cmp(&b.time));
        Self(rows)
    }

    // Visit nearest first so a matching line ends the search even on long tracks.
    fn near(&self, time: f64, window: f64) -> impl Iterator<Item = &Row> {
        let split = self.0.partition_point(|row| row.time < time);
        let (mut before, mut after) = self.0.split_at(split);
        std::iter::from_fn(move || {
            let left = before.last().map_or(f64::INFINITY, |row| time - row.time);
            let right = after.first().map_or(f64::INFINITY, |row| row.time - time);
            if left.min(right) > window {
                return None;
            }
            if left <= right {
                before.split_off_last()
            } else {
                after.split_off_first()
            }
        })
    }

    fn offset_from(&self, donor: &Timeline, work: &mut Work) -> Option<f64> {
        let mut offsets = Vec::new();
        let mut eligible = 0;
        for row in self.0.iter().filter(|row| row.len >= 2) {
            eligible += 1;
            for other in donor.near(row.time, OFFSET_WINDOW) {
                work.spend(32)?;
                if row.matches(other, work)? {
                    offsets.push(row.time - other.time);
                    break;
                }
            }
        }
        let minimum = match eligible {
            0..=1 => 1,
            2..=5 => 2,
            _ => 3,
        };
        if offsets.len() < minimum {
            return None;
        }
        offsets.sort_by(f64::total_cmp);
        let last = offsets.len() - 1;
        if offsets[last * 80 / 100] - offsets[last * 20 / 100] > 3.0 {
            return None;
        }
        let median = offsets[offsets.len() / 2];
        Some(if median.abs() < 0.05 { 0.0 } else { median })
    }
}

#[derive(Clone, Copy, Default)]
struct Extra<'a> {
    translation: Option<&'a str>,
    roman: Option<&'a str>,
}

impl<'a> Extra<'a> {
    fn read(line: &'a LyricLine) -> Self {
        let text =
            |value: &'a Option<String>| value.as_deref().map(str::trim).filter(|s| !s.is_empty());
        Self {
            translation: text(&line.translated),
            roman: text(&line.roman),
        }
    }

    fn is_empty(self) -> bool {
        self.translation.is_none() && self.roman.is_none()
    }

    fn fill(&mut self, other: Self) {
        self.translation = self.translation.or(other.translation);
        self.roman = self.roman.or(other.roman);
    }

    fn missing_from(self, existing: Extra<'_>) -> Self {
        Self {
            translation: self.translation.filter(|_| existing.translation.is_none()),
            roman: self.roman.filter(|_| existing.roman.is_none()),
        }
    }
}

fn tracks(lines: &[LyricLine]) -> Extra<'_> {
    let mut tracks = Extra::default();
    for line in lines {
        tracks.fill(Extra::read(line));
    }
    tracks
}

// Stage borrowed additions. An exhausted comparison budget discards the entire
// donor, so a partial result cannot hide a missing track from the next donor.
fn align<'a>(
    target: &Timeline,
    count: usize,
    lines: &'a [LyricLine],
    existing: Extra<'_>,
    work: &mut Work,
) -> Option<Vec<Extra<'a>>> {
    let donor = Timeline::new(lines);
    let offset = target.offset_from(&donor, work)?;
    let mut additions = vec![Extra::default(); count];
    for row in &donor.0 {
        let extra = Extra::read(&lines[row.index]).missing_from(existing);
        if extra.is_empty() {
            continue;
        }
        let expected = row.time + offset;
        let mut best = None;
        for candidate in target.near(expected, MATCH_WINDOW) {
            work.spend(32)?;
            if extra.missing_from(additions[candidate.index]).is_empty() {
                continue;
            }
            if row.matches(candidate, work)? {
                best = Some(candidate.index);
                break;
            }
            if best.is_none() && (candidate.time - expected).abs() <= 0.5 {
                best = Some(candidate.index);
            }
        }
        if let Some(index) = best {
            additions[index].fill(extra);
        }
    }
    Some(additions)
}

pub(super) fn supplement<'a>(
    target: &mut Arc<Vec<LyricLine>>,
    donors: impl IntoIterator<Item = &'a [LyricLine]>,
    cancelled: &dyn Fn() -> bool,
) -> bool {
    let mut work = Work(16_000_000, cancelled);
    let mut timeline = None;
    let mut applied = false;
    for donor in donors {
        let existing = tracks(target);
        if cancelled()
            || work.0 == 0
            || (existing.translation.is_some() && existing.roman.is_some())
        {
            break;
        }
        if tracks(donor).missing_from(existing).is_empty() {
            continue;
        }
        let index = timeline.get_or_insert_with(|| Timeline::new(target));
        let Some(additions) = align(index, target.len(), donor, existing, &mut work) else {
            continue;
        };
        let validated = validate_with_auxiliary(target, |index, line| {
            let extra = additions[index];
            [
                extra.translation.or(line.translated.as_deref()),
                extra.roman.or(line.roman.as_deref()),
            ]
        });
        if validated.is_err() || !additions.iter().any(|extra| !extra.is_empty()) {
            continue;
        }
        for (line, extra) in Arc::make_mut(target).iter_mut().zip(additions) {
            if let Some(text) = extra.translation {
                line.translated = Some(text.to_owned());
            }
            if let Some(text) = extra.roman {
                line.roman = Some(text.to_owned());
            }
            applied |= !extra.is_empty();
        }
    }
    applied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_is_missing_for_both_tracks() {
        let mut target = Arc::new(vec![plain_line(1., "hello", Some(""), Some("  "))]);
        let donor = [plain_line(
            1.,
            "hello",
            Some(" translated "),
            Some(" roman "),
        )];
        assert!(supplement(&mut target, [donor.as_slice()], &|| false));
        assert_eq!(target[0].translated.as_deref(), Some("translated"));
        assert_eq!(target[0].roman.as_deref(), Some("roman"));
    }

    #[test]
    fn sparse_timelines_visit_only_neighbors_even_at_the_line_limit() {
        let mut target: Arc<Vec<_>> = Arc::new(
            (0..20_000)
                .map(|n| plain_line(n as f64 * 3., "hello", None, None))
                .collect(),
        );
        let donor = target
            .iter()
            .rev()
            .map(|line| plain_line(line.time, "hello", Some("text"), None))
            .collect::<Vec<_>>();
        assert!(supplement(&mut target, [donor.as_slice()], &|| false));
        assert!(
            target
                .iter()
                .all(|line| line.translated.as_deref() == Some("text"))
        );
    }

    #[test]
    fn dense_timestamps_exhaust_shared_work_without_publishing_partial_tracks() {
        let mut target = Arc::new(vec![plain_line(1., "same", Some(""), None); 2_000]);
        let donor = vec![plain_line(1., "same", Some("text"), None); 2_000];
        let original = target.clone();
        assert!(!supplement(&mut target, [donor.as_slice()], &|| false));
        assert_eq!(target, original);
    }

    #[test]
    fn oversized_additions_are_discarded_before_writing_either_track() {
        let mut target = Arc::new(vec![plain_line(1., "hello", Some(" "), None)]);
        let donor = [plain_line(
            1.,
            "hello",
            Some("translated"),
            Some(&"x".repeat(8 * 1024 * 1024)),
        )];
        assert!(!supplement(&mut target, [donor.as_slice()], &|| false));
        assert_eq!(target[0].translated.as_deref(), Some(" "));
        assert!(target[0].roman.is_none());
    }

    #[test]
    fn fuzzy_match_charges_lcs_and_preserves_character_order() {
        let rows = Timeline::new(&[
            plain_line(1., "abcdef", None, None),
            plain_line(2., "abCdxz", None, None),
            plain_line(3., "fedcba", None, None),
        ])
        .0;
        assert_eq!(rows[0].matches(&rows[1], &mut Work(20, &|| false)), None);
        assert_eq!(
            rows[0].matches(&rows[1], &mut Work(100, &|| false)),
            Some(true)
        );
        assert_eq!(
            rows[0].matches(&rows[2], &mut Work(100, &|| false)),
            Some(false)
        );
    }

    fn plain_line(
        time: f64,
        text: &str,
        translated: Option<&str>,
        roman: Option<&str>,
    ) -> LyricLine {
        LyricLine {
            time,
            end_time: Some(time + 3.0),
            text: text.into(),
            translated: translated.map(str::to_owned),
            roman: roman.map(str::to_owned),
            words: None,
            speaker: None,
            background: Vec::new(),
        }
    }

    #[test]
    fn supplements_missing_translations_across_shifted_cross_source_lines_without_polluting_credits()
     {
        let mut target = Arc::new(vec![
            plain_line(0.0, "ポケットをふくらませて - rionos", None, None),
            plain_line(9.55, "词：麻枝准", None, None),
            plain_line(28.75, "忙しく時は過ぎて", None, None),
            plain_line(33.53, "またひとつ大きくなって", None, None),
            plain_line(38.50, "それでも自転車乗って", None, None),
        ]);
        let donor = vec![
            plain_line(8.00, "小提琴：斎藤千穗", None, None),
            plain_line(
                28.00,
                "忙しく時は過ぎて",
                Some("时光匆匆而过"),
                Some("isogashiku"),
            ),
            plain_line(
                32.70,
                "またひとつ大きくなって",
                Some("年纪又大了一岁"),
                Some("mata hitotsu"),
            ),
            plain_line(
                37.77,
                "それでも自転車乗って",
                Some("但我还是坐上自行车"),
                Some("soredemo"),
            ),
        ];

        assert!(supplement(&mut target, [donor.as_slice()], &|| false));
        assert_eq!(target[0].translated, None);
        assert_eq!(target[1].translated, None);
        assert_eq!(target[2].translated.as_deref(), Some("时光匆匆而过"));
        assert_eq!(target[2].roman.as_deref(), Some("isogashiku"));
        assert_eq!(target[3].translated.as_deref(), Some("年纪又大了一岁"));
        assert_eq!(target[4].translated.as_deref(), Some("但我还是坐上自行车"));
    }

    #[test]
    fn keeps_existing_target_translations_and_rejects_mismatched_donor() {
        let mut target = Arc::new(vec![
            plain_line(1.0, "first lyric line", Some("自有翻译"), None),
            plain_line(5.0, "second lyric line", None, None),
            plain_line(9.0, "third lyric line", None, None),
        ]);
        let donor = vec![
            plain_line(1.0, "first lyric line", Some("其他翻译"), Some("ro1")),
            plain_line(5.0, "second lyric line", Some("其他翻译2"), Some("ro2")),
            plain_line(9.0, "third lyric line", Some("其他翻译3"), Some("ro3")),
        ];

        assert!(supplement(&mut target, [donor.as_slice()], &|| false));
        assert_eq!(target[0].translated.as_deref(), Some("自有翻译"));
        assert_eq!(target[1].translated, None);
        assert_eq!(target[0].roman.as_deref(), Some("ro1"));
        assert_eq!(target[1].roman.as_deref(), Some("ro2"));

        let mut unrelated = Arc::new(vec![
            plain_line(1.0, "completely different alpha", None, None),
            plain_line(5.0, "completely different beta", None, None),
            plain_line(9.0, "completely different gamma", None, None),
        ]);
        assert!(!supplement(&mut unrelated, [donor.as_slice()], &|| false));
        assert!(unrelated.iter().all(|line| line.translated.is_none()));
    }
}
