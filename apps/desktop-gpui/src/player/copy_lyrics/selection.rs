use crate::{lyric_content::LyricLine, service_adapter::state::Playback};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) enum CopyFilter {
    Translation,
    Romanization,
    BlankLines,
    Title,
    Artist,
}

impl CopyFilter {
    pub(super) const ALL: [Self; 5] = [
        Self::Translation,
        Self::Romanization,
        Self::BlankLines,
        Self::Title,
        Self::Artist,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Translation => crate::tr!("player.translation"),
            Self::Romanization => crate::tr!("player.romaji"),
            Self::BlankLines => crate::tr!("player.blank_line"),
            Self::Title => crate::tr!("player.title"),
            Self::Artist => crate::tr!("assets.artists"),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct CopyFilters {
    pub translation: bool,
    pub romanization: bool,
    pub blank_lines: bool,
    pub title: bool,
    pub artist: bool,
}

impl CopyFilters {
    pub(super) fn enabled(self, filter: CopyFilter) -> bool {
        match filter {
            CopyFilter::Translation => self.translation,
            CopyFilter::Romanization => self.romanization,
            CopyFilter::BlankLines => self.blank_lines,
            CopyFilter::Title => self.title,
            CopyFilter::Artist => self.artist,
        }
    }

    pub(super) fn toggle(&mut self, filter: CopyFilter) {
        let enabled = match filter {
            CopyFilter::Translation => &mut self.translation,
            CopyFilter::Romanization => &mut self.romanization,
            CopyFilter::BlankLines => &mut self.blank_lines,
            CopyFilter::Title => &mut self.title,
            CopyFilter::Artist => &mut self.artist,
        };
        *enabled = !*enabled;
    }
}

pub(super) struct Selection {
    pub lines: Arc<Vec<LyricLine>>,
    pub picked: Vec<bool>,
    pub filters: CopyFilters,
    count: usize,
    title: String,
    artist: String,
}
impl Default for Selection {
    fn default() -> Self {
        Self {
            lines: Arc::default(),
            picked: Vec::new(),
            filters: CopyFilters {
                translation: true,
                romanization: true,
                blank_lines: false,
                title: true,
                artist: true,
            },
            count: 0,
            title: String::new(),
            artist: String::new(),
        }
    }
}
impl Selection {
    pub fn reset(&mut self, playback: &Playback, lines: Arc<Vec<LyricLine>>) {
        self.count = lines.len();
        self.picked = vec![true; lines.len()];
        self.lines = lines;
        self.title.clone_from(&playback.title);
        self.artist.clone_from(&playback.artist);
    }
    pub fn count(&self) -> usize {
        self.count
    }
    pub fn toggle(&mut self, index: usize) {
        self.picked[index] = !self.picked[index];
        if self.picked[index] {
            self.count += 1;
        } else {
            self.count -= 1;
        }
    }
    pub fn select_all(&mut self) {
        let all = self.count != self.lines.len();
        self.picked.fill(all);
        self.count = if all { self.lines.len() } else { 0 };
    }
    pub fn invert(&mut self) {
        for picked in &mut self.picked {
            *picked = !*picked;
        }
        self.count = self.lines.len() - self.count;
    }
    pub fn suffix(&self) -> String {
        match (self.filters.title, self.filters.artist) {
            (true, true) => format!("——《{}》 - {}", self.title, self.artist),
            (true, false) => format!("——《{}》", self.title),
            (false, true) => format!("—— {}", self.artist),
            _ => String::new(),
        }
    }
    pub fn text(&self) -> String {
        let separator = if self.filters.blank_lines {
            "\n\n"
        } else {
            "\n"
        };
        let mut rows: Vec<String> = self
            .lines
            .iter()
            .zip(&self.picked)
            .filter(|(_, picked)| **picked)
            .map(|(line, _)| {
                std::iter::once(line.text.as_str())
                    .chain(
                        crate::lyric_content::secondary_lines(
                            line,
                            self.filters.translation,
                            self.filters.romanization,
                        )
                        .map(|(_, text)| text),
                    )
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|s| !s.is_empty())
            .collect();
        let suffix = self.suffix();
        if !suffix.is_empty() {
            rows.push(suffix);
        }
        rows.join(separator)
    }

    pub fn source_text(&self) -> String {
        self.lines
            .iter()
            .zip(&self.picked)
            .filter(|(_, picked)| **picked)
            .map(|(line, _)| line.text.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(if self.filters.blank_lines {
                "\n\n"
            } else {
                "\n"
            })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_keeps_source_order_translation_and_metadata_filters() {
        let mut selection = Selection::default();
        let p = Playback {
            title: "曲名".into(),
            artist: "歌手".into(),
            ..Default::default()
        };
        let lines = Arc::new(
            (0..3)
                .map(|i| LyricLine {
                    time: i as f64,
                    end_time: None,
                    text: format!("第{i}行"),
                    translated: Some("翻译".into()),
                    roman: Some("romaji".into()),
                    words: vec![],
                    speaker: None,
                    background: vec![],
                })
                .collect(),
        );
        selection.reset(&p, lines);
        selection.toggle(1);
        selection.filters = CopyFilters {
            translation: true,
            romanization: false,
            blank_lines: true,
            title: true,
            artist: false,
        };
        assert_eq!(selection.text(), "第0行\n翻译\n\n第2行\n翻译\n\n——《曲名》");
        selection.invert();
        assert_eq!(selection.count(), 1);
        selection.filters = CopyFilters {
            translation: false,
            romanization: true,
            blank_lines: false,
            title: false,
            artist: false,
        };
        assert_eq!(selection.text(), "第1行\nromaji");
        selection.select_all();
        assert_eq!(selection.count(), 3);
        selection.select_all();
        assert_eq!(selection.count(), 0);
        assert!(selection.text().is_empty());
    }
}
