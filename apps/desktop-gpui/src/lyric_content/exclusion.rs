use super::LyricLine;
use crate::preferences::LyricExclusion;
use regex::{Regex, RegexBuilder};
use std::sync::{Arc, LazyLock};

static CREDIT: LazyLock<Regex> = LazyLock::new(|| {
    let labels = include_str!("credit_labels.txt")
        .lines()
        .collect::<Vec<_>>()
        .join("|");
    RegexBuilder::new(&format!(r"^(?:{labels})\s*[:：]\s*\S"))
        .case_insensitive(true)
        .build()
        .expect("built-in credit pattern")
});

#[derive(Default)]
pub(crate) struct Filter {
    enabled: bool,
    keywords: Vec<String>,
    regexes: Vec<Regex>,
}

impl Filter {
    pub fn new(config: &LyricExclusion) -> Self {
        if !config.enabled {
            return Self::default();
        }
        let bounded =
            |rule: &&String| !rule.is_empty() && rule.len() <= LyricExclusion::MAX_RULE_BYTES;
        Self {
            enabled: true,
            keywords: config
                .keywords
                .iter()
                .filter(bounded)
                .take(LyricExclusion::MAX_RULES)
                .map(|keyword| keyword.to_lowercase())
                .collect(),
            regexes: config
                .regexes
                .iter()
                .filter(bounded)
                .take(LyricExclusion::MAX_RULES)
                .filter_map(|pattern| Self::regex(pattern).ok())
                .collect(),
        }
    }

    pub fn regex(pattern: &str) -> Result<Regex, regex::Error> {
        RegexBuilder::new(pattern)
            .case_insensitive(true)
            .size_limit(256 * 1024)
            .build()
    }

    pub fn apply(
        &self,
        lines: &Arc<Vec<LyricLine>>,
        title: &str,
        artist: &str,
    ) -> Arc<Vec<LyricLine>> {
        if !self.enabled || lines.is_empty() {
            return lines.clone();
        }
        let title_credit = (!title.trim().is_empty() && !artist.trim().is_empty())
            .then(|| format!("{} - {}", title.trim(), artist.trim()));
        let first = lines
            .iter()
            .enumerate()
            .position(|(index, line)| {
                let text = line.text.trim();
                !(CREDIT.is_match(text) || index == 0 && title_credit.as_deref() == Some(text))
            })
            .unwrap_or(lines.len());
        let last = lines
            .iter()
            .rposition(|line| !CREDIT.is_match(line.text.trim()))
            .map_or(first, |index| (index + 1).max(first));
        let keep = |line: &&LyricLine| {
            let text = line.text.trim();
            let matches_keyword = !self.keywords.is_empty()
                && text.split_once([':', '：']).is_some_and(|(prefix, _)| {
                    let prefix = prefix.trim().to_lowercase();
                    self.keywords.contains(&prefix)
                });
            !matches_keyword && !self.regexes.iter().any(|regex| regex.is_match(text))
        };
        let kept = lines[first..last].iter().filter(keep);
        if first == 0 && last == lines.len() && kept.clone().count() == lines.len() {
            return lines.clone();
        }
        Arc::new(kept.cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_credits_and_rules_without_discarding_the_unfiltered_timeline() {
        let texts = [
            "Song - Artist",
            "作词：Someone",
            "First",
            "BLANK",
            "曲：这是歌的一部分",
            "Second",
            "混音: Someone",
        ];
        let lines = Arc::new(
            texts
                .into_iter()
                .enumerate()
                .map(|(index, text)| LyricLine {
                    time: index as f64,
                    end_time: None,
                    text: text.into(),
                    translated: None,
                    roman: None,
                    words: vec![],
                    speaker: None,
                    background: vec![],
                })
                .collect::<Vec<_>>(),
        );
        let filter = Filter::new(&LyricExclusion {
            regexes: vec!["^BLANK$".into()],
            ..LyricExclusion::default()
        });
        let visible = filter.apply(&lines, "Song", "Artist");
        assert_eq!(
            visible.iter().map(|line| line.time).collect::<Vec<_>>(),
            [2., 4., 5.]
        );
        assert!(Arc::ptr_eq(
            &Filter::default().apply(&lines, "Song", "Artist"),
            &lines
        ));
    }
}
