use crate::application::lyrics::LyricLine;
use ferrous_opencc::{OpenCC, config::BuiltinConfig};
use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

/// SPlayer-Next / lyric-kit `compareLyrics` thresholds.
const MIN_BASELINE_TOKENS: usize = 10;
const MAX_ALIGN_CELLS: usize = 16_000_000;
// Non-identical sequences that meet both coverage thresholds and the matrix
// bound have at most sqrt(16M / 0.4) tokens per side. Leave headroom for the
// exact path while capping memory before building either complete token list.
const MAX_TOKENS: usize = 8192;
const MAX_MATCH_BYTES: usize = 256 * 1024;
const MIN_BASELINE_COVERAGE: f64 = 0.6;
const MIN_CANDIDATE_COVERAGE: f64 = 0.4;
const MIN_ANCHORS: usize = 3;
const MAX_OFFSET_SPREAD_SECS: f64 = 3.0;
const MIN_SHIFT_SECS: f64 = 1.0;
const MAX_SHIFT_SPREAD_SECS: f64 = 1.0;
const MAX_AUTO_SHIFT_SECS: f64 = 10.0;

const CJK_FILLERS: &str = "啊嗯哦噢喔呀哎唉呃哈啦呵嘿";
const FILLER_TOKENS: &[&str] = &[
    "ah", "hey", "hmm", "huh", "la", "mm", "na", "oh", "ooh", "uh", "um", "whoa", "woo", "wow",
    "yeah", "yo",
];

const METADATA_CREDIT_PREFIXES: &[&str] = &[
    "词",
    "曲",
    "作词",
    "作曲",
    "编曲",
    "演唱",
    "原唱",
    "制作",
    "制作人",
    "录音",
    "混音",
    "母带",
    "监制",
    "出品",
    "发行",
    "和声",
    "合声",
    "翻译",
    "歌手",
    "专辑",
    "词曲",
    "吉他",
    "贝斯",
    "鼓",
    "钢琴",
    "弦乐",
    "小提琴",
    "统筹",
    "策划",
    "企划",
    "版权",
    "作詞",
    "編曲",
    "製作",
    "錄音",
    "監製",
    "發行",
    "翻譯",
    "lyrics",
    "lyricist",
    "composer",
    "composed by",
    "arranger",
    "arranged by",
    "artist",
    "producer",
    "mixed by",
    "mixing",
    "mastered by",
    "mastering",
    "vocals",
    "album",
    "recorded by",
    "recording",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CompareVerdict {
    Same,
    Shifted(f64),
    Different,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct MatchMetadata<'a> {
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
}

fn is_han(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{2A6DF}'
    )
}

fn is_cjk_single_token(ch: char) -> bool {
    is_han(ch)
        || matches!(
            ch,
            '\u{3040}'..='\u{309F}' // Hiragana
                | '\u{30A0}'..='\u{30FF}' // Katakana
                | '\u{31F0}'..='\u{31FF}' // Katakana Phonetic Extensions
                | '\u{AC00}'..='\u{D7AF}' // Hangul Syllables
                | '\u{1100}'..='\u{11FF}' // Hangul Jamo
                | '\u{3130}'..='\u{318F}' // Hangul Compatibility Jamo
        )
}

fn is_filler_token(token: &str) -> bool {
    FILLER_TOKENS.contains(&token)
}

pub(super) fn normalize_line_text(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_metadata_credit_line(text: &str, meta: MatchMetadata<'_>) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if let Some((prefix, value)) = trimmed.split_once([':', '：']) {
        let label = prefix.trim().to_ascii_lowercase();
        if !value.trim().is_empty()
            && METADATA_CREDIT_PREFIXES.iter().any(|known| {
                label
                    .strip_prefix(*known)
                    .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(' '))
            })
        {
            return true;
        }
    }
    if trimmed.contains(" - ") {
        let norm_line = normalize_line_text(trimmed);
        if let Some(title) = meta
            .title
            .map(normalize_line_text)
            .filter(|s| !s.is_empty())
            && norm_line.contains(&title)
        {
            return true;
        }
        if let Some(artist) = meta
            .artist
            .map(normalize_line_text)
            .filter(|s| !s.is_empty())
            && norm_line.contains(&artist)
        {
            return true;
        }
    }
    false
}

/// Shared across all candidate and Traditional-to-Simplified comparisons in one
/// resolution. Exact comparisons never consume the quadratic work allowance.
pub(super) struct AlignmentBudget(AtomicUsize);

impl Default for AlignmentBudget {
    fn default() -> Self {
        Self(AtomicUsize::new(2 * MAX_ALIGN_CELLS))
    }
}

impl AlignmentBudget {
    fn reserve(&self, cells: usize) -> bool {
        cells <= MAX_ALIGN_CELLS
            && self
                .0
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    n.checked_sub(cells)
                })
                .is_ok()
    }
}

#[derive(Default)]
struct TokenizedLines {
    symbols: Vec<u32>,
    // (first token index, line time), ordered by token index.
    starts: Vec<(usize, f64)>,
}

impl TokenizedLines {
    fn push(&mut self, symbol: u32) -> Option<()> {
        if self.symbols.len() >= MAX_TOKENS {
            return None;
        }
        self.symbols.push(symbol);
        Some(())
    }

    // Backtracking visits indices in strictly decreasing order.
    fn take_start(&mut self, index: usize) -> Option<f64> {
        while self.starts.last()?.0 > index {
            self.starts.pop();
        }
        let &(start, time) = self.starts.last()?;
        (start == index).then_some(time)
    }
}

fn tokenize_lines(
    lines: &[LyricLine],
    meta: MatchMetadata<'_>,
    words: &mut HashMap<String, u32>,
    converter: Option<&OpenCC>,
    cancelled: &impl Fn() -> bool,
) -> Option<TokenizedLines> {
    let mut remaining = MAX_MATCH_BYTES;
    for line in lines {
        remaining = remaining.checked_sub(line.text.len())?;
    }
    let mut start = 0;
    while start < lines.len() && is_metadata_credit_line(&lines[start].text, meta) {
        start += 1;
    }
    let mut end = lines.len();
    while end > start && is_metadata_credit_line(&lines[end - 1].text, meta) {
        end -= 1;
    }
    let mut tokens = TokenizedLines::default();
    let mut word = String::new();
    let mut flush = |word: &mut String, tokens: &mut TokenizedLines| -> Option<()> {
        if !word.is_empty() && !is_filler_token(word) {
            // Unicode scalars occupy the low range. An interned word ID always
            // lies above that range, and both sides use the same dictionary.
            let id = if let Some(&id) = words.get(word.as_str()) {
                id
            } else {
                let id = u32::MAX - words.len() as u32;
                words.insert(std::mem::take(word), id);
                id
            };
            tokens.push(id)?;
        }
        word.clear();
        Some(())
    };
    for line in &lines[start..end] {
        if cancelled() {
            return None;
        }
        if !line.time.is_finite() {
            continue;
        }
        let before = tokens.symbols.len();
        let converted;
        let text = if let Some(converter) = converter
            && line.text.chars().any(is_han)
        {
            converted = converter.convert(&line.text);
            converted.as_str()
        } else {
            &line.text
        };
        for ch in text.chars() {
            if matches!(ch, '\'' | '’' | '`') {
                continue;
            }
            if is_cjk_single_token(ch) {
                if !word.is_empty() {
                    flush(&mut word, &mut tokens)?;
                }
                if !CJK_FILLERS.contains(ch) {
                    tokens.push(ch as u32)?;
                }
            } else if ch.is_alphanumeric() {
                word.extend(ch.to_lowercase());
            } else {
                flush(&mut word, &mut tokens)?;
            }
        }
        flush(&mut word, &mut tokens)?;
        if tokens.symbols.len() > before {
            tokens.starts.push((before, line.time));
        }
    }
    Some(tokens)
}

// Equal tokens always take the diagonal. For unequal tokens a single bit
// distinguishes left from up, preserving the original preference for up on ties.
fn align_tokens(
    baseline: &[u32],
    candidate: &[u32],
    budget: &AlignmentBudget,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<(usize, usize)>> {
    let cols = candidate.len();
    let cells = baseline.len().checked_mul(cols)?;
    if !budget.reserve(cells) || cancelled() {
        return None;
    }
    let mut left_steps = vec![0u64; cells.div_ceil(64)];
    let mut lengths = vec![0u16; cols + 1];
    for (row, &token) in baseline.iter().enumerate() {
        if row % 16 == 0 && cancelled() {
            return None;
        }
        let mut diagonal = 0;
        let mut left = 0;
        for (col, (&other, score)) in candidate.iter().zip(&mut lengths[1..]).enumerate() {
            let above = *score;
            if token == other {
                *score = diagonal + 1;
            } else if left > above {
                *score = left;
                let cell = row * cols + col;
                left_steps[cell / 64] |= 1 << (cell % 64);
            }
            diagonal = above;
            left = *score;
        }
    }
    let mut pairs = Vec::with_capacity(usize::from(lengths[cols]));
    let (mut row, mut col) = (baseline.len(), cols);
    while row != 0 && col != 0 {
        let cell = (row - 1) * cols + col - 1;
        if baseline[row - 1] == candidate[col - 1] {
            row -= 1;
            col -= 1;
            pairs.push((row, col));
        } else if left_steps[cell / 64] & (1 << (cell % 64)) != 0 {
            col -= 1;
        } else {
            row -= 1;
        }
    }
    Some(pairs)
}

fn compare_lyrics_raw(
    baseline: &[LyricLine],
    candidate: &[LyricLine],
    meta: MatchMetadata<'_>,
    budget: &AlignmentBudget,
    converter: Option<&OpenCC>,
    cancelled: &impl Fn() -> bool,
) -> CompareVerdict {
    let mut words = HashMap::new();
    let Some(mut base) = tokenize_lines(baseline, meta, &mut words, converter, cancelled) else {
        return CompareVerdict::Unknown;
    };
    if base.symbols.len() < MIN_BASELINE_TOKENS {
        return CompareVerdict::Unknown;
    }
    let Some(mut other) = tokenize_lines(candidate, meta, &mut words, converter, cancelled) else {
        return CompareVerdict::Unknown;
    };
    drop(words);
    if other.symbols.is_empty() {
        return CompareVerdict::Unknown;
    }
    let mut offsets = Vec::with_capacity(base.starts.len().min(other.starts.len()));
    if base.symbols == other.symbols {
        // Token equality fixes every diagonal. Only coincident line starts can
        // contribute offsets, even when the two sources break lines differently.
        for (index, time) in base.starts.into_iter().rev() {
            if let Some(other_time) = other.take_start(index) {
                offsets.push(other_time - time);
            }
        }
    } else {
        let base_len = base.symbols.len();
        let other_len = other.symbols.len();
        let enough = |n: usize| {
            n as f64 >= MIN_BASELINE_COVERAGE * base_len as f64
                && n as f64 >= MIN_CANDIDATE_COVERAGE * other_len as f64
        };
        if !enough(base_len.min(other_len)) {
            return CompareVerdict::Different;
        }
        let Some(pairs) = align_tokens(&base.symbols, &other.symbols, budget, cancelled) else {
            return CompareVerdict::Unknown;
        };
        if !enough(pairs.len()) {
            return CompareVerdict::Different;
        }
        for (i, j) in pairs {
            if let (Some(from), Some(to)) = (base.take_start(i), other.take_start(j)) {
                offsets.push(to - from);
            }
        }
    }
    if offsets.len() < MIN_ANCHORS {
        return CompareVerdict::Unknown;
    }

    offsets.sort_by(f64::total_cmp);
    let last = offsets.len() - 1;
    let offset = offsets[offsets.len() / 2];
    let spread = offsets[last * 80 / 100] - offsets[last * 20 / 100];
    if spread > MAX_OFFSET_SPREAD_SECS {
        return CompareVerdict::Different;
    }
    if offset.abs() < MIN_SHIFT_SECS {
        return CompareVerdict::Same;
    }
    if spread <= MAX_SHIFT_SPREAD_SECS {
        CompareVerdict::Shifted(offset)
    } else {
        CompareVerdict::Different
    }
}

fn t2s_converter() -> Option<&'static OpenCC> {
    static CONVERTER: OnceLock<Option<OpenCC>> = OnceLock::new();
    CONVERTER
        .get_or_init(|| OpenCC::from_config(BuiltinConfig::T2s).ok())
        .as_ref()
}

pub(super) fn verify_candidate_offset(
    baseline: &[LyricLine],
    candidate: &[LyricLine],
    meta: MatchMetadata<'_>,
    budget: &AlignmentBudget,
    cancelled: impl Fn() -> bool,
) -> Option<f64> {
    let mut verdict = compare_lyrics_raw(baseline, candidate, meta, budget, None, &cancelled);
    if verdict == CompareVerdict::Different
        && !cancelled()
        && baseline
            .iter()
            .chain(candidate)
            .any(|line| line.text.chars().any(is_han))
        && let Some(converter) = t2s_converter()
    {
        verdict = compare_lyrics_raw(
            baseline,
            candidate,
            meta,
            budget,
            Some(converter),
            &cancelled,
        );
    }
    match verdict {
        CompareVerdict::Same => Some(0.0),
        CompareVerdict::Shifted(offset) if offset.abs() <= MAX_AUTO_SHIFT_SECS => Some(offset),
        _ => None,
    }
}

#[cfg(test)]
pub(super) fn lyric_time_offset(baseline: &[LyricLine], candidate: &[LyricLine]) -> Option<f64> {
    verify_candidate_offset(
        baseline,
        candidate,
        MatchMetadata::default(),
        &AlignmentBudget::default(),
        || false,
    )
}

#[cfg(test)]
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

    #[test]
    fn packed_trace_preserves_diagonals_and_upward_ties() {
        // Reference the old three-way trace, including repeated words crossing
        // a packed bit boundary. A correct length alone cannot prove timing.
        fn reference(a: &[u32], b: &[u32]) -> Vec<(usize, usize)> {
            let mut scores = vec![vec![0; b.len() + 1]; a.len() + 1];
            for (i, left) in a.iter().enumerate() {
                for (j, right) in b.iter().enumerate() {
                    scores[i + 1][j + 1] = if left == right {
                        scores[i][j] + 1
                    } else {
                        scores[i][j + 1].max(scores[i + 1][j])
                    };
                }
            }
            let (mut i, mut j) = (a.len(), b.len());
            let mut pairs = Vec::new();
            while i > 0 && j > 0 {
                if a[i - 1] == b[j - 1] {
                    i -= 1;
                    j -= 1;
                    pairs.push((i, j));
                } else if scores[i - 1][j] >= scores[i][j - 1] {
                    i -= 1;
                } else {
                    j -= 1;
                }
            }
            pairs
        }
        let budget = super::AlignmentBudget::default();
        let mut state = 7u32;
        let mut sequence = |n: usize| {
            (0..n)
                .map(|_| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    state >> 29
                })
                .collect::<Vec<_>>()
        };
        for n in [1, 2, 4, 17, 63, 64, 65, 89] {
            for m in [1, 8, 13, 35, 63, 64, 65, 129] {
                let (a, b) = (sequence(n), sequence(m));
                assert_eq!(
                    super::align_tokens(&a, &b, &budget, &|| false).unwrap(),
                    reference(&a, &b)
                );
            }
        }
    }

    #[test]
    fn identical_tokens_use_shared_line_starts_without_alignment_credit() {
        let budget = super::AlignmentBudget(std::sync::atomic::AtomicUsize::new(0));
        let mut base = lines([1., 4., 7.]);
        for row in &mut base {
            row.text = "月".repeat(1400);
        }
        let mut candidate = base.clone();
        shift_lyrics(&mut candidate, 2.);
        let check = |candidate: &[LyricLine]| {
            super::verify_candidate_offset(&base, candidate, Default::default(), &budget, || false)
        };
        assert_eq!(check(&candidate), Some(2.));
        candidate[1].text.pop();
        candidate[0].text.push('月');
        assert_eq!(
            check(&candidate),
            None,
            "only two line starts still coincide"
        );
        candidate[1].text = "月".repeat(super::MAX_TOKENS);
        assert_eq!(check(&candidate), None);
    }

    #[test]
    fn candidate_work_is_bounded_and_checks_cancellation_inside_alignment() {
        let budget = super::AlignmentBudget::default();
        assert!(budget.reserve(super::MAX_ALIGN_CELLS));
        assert!(budget.reserve(super::MAX_ALIGN_CELLS));
        assert!(!budget.reserve(1));
        let polls = std::cell::Cell::new(0);
        let result = super::align_tokens(&[1; 128], &[2; 128], &Default::default(), &|| {
            polls.set(polls.get() + 1);
            polls.get() == 4
        });
        assert!(result.is_none());
        assert_eq!(polls.get(), 4);
    }

    fn lines(times: [f64; 3]) -> Vec<LyricLine> {
        [
            "first matching lyric line",
            "second matching lyric line",
            "third matching lyric line",
        ]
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
