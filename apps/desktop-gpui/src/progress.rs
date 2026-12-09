//! Presentation rules shared by both seek rails, in service seconds.
use crate::{
    formatting::timestamp,
    lyric_content::{LyricLine, active_line},
};

/// Next prefers an upcoming line within 2.5s, otherwise the current line's
/// start for up to 10s. A long instrumental gap keeps the requested position.
pub fn snap(lines: &[LyricLine], position: f64) -> f64 {
    let current = active_line(lines, position);
    let next = current.map_or(0, |index| index + 1);
    if let Some(line) = lines.get(next)
        && line.time - position <= 2.5
    {
        return line.time;
    }
    if let Some(line) = current.and_then(|index| lines.get(index))
        && position - line.time <= 10.
    {
        return line.time;
    }
    position
}

pub fn tooltip(lines: &[LyricLine], position: f64, offset: f64, lyrics: bool) -> String {
    let time = timestamp(position);
    let text = lyrics
        .then(|| active_line(lines, position + offset))
        .flatten()
        .and_then(|index| lines.get(index))
        .map(|line| line.text.as_str());
    match text.filter(|text| !text.is_empty()) {
        Some(text) => {
            let mut excerpt: String = text.chars().take(30).collect();
            if text.chars().count() > 30 {
                excerpt.push_str("...");
            }
            format!("{time} / {excerpt}")
        }
        None => time,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lyric_snap_preserves_intro_gaps_and_prefers_upcoming_boundary() {
        let lines = [5., 12., 40.].map(|time| LyricLine {
            time,
            end_time: None,
            text: "歌词".into(),
            translated: None,
            roman: None,
            words: Vec::new(),
            speaker: None,
            background: vec![],
        });
        assert_eq!(snap(&lines, 1.), 1.);
        assert_eq!(snap(&lines, 2.5), 5.);
        assert_eq!(snap(&lines, 9.49), 5.);
        assert_eq!(snap(&lines, 9.5), 12.);
        assert_eq!(snap(&lines, 22.), 12.);
        assert_eq!(snap(&lines, 22.01), 22.01);
        assert_eq!(snap(&lines, 37.5), 40.);
        assert_eq!(snap(&lines, 55.), 55.);
        assert_eq!(snap(&[], 7.), 7.);
        assert_eq!(tooltip(&lines, 1., 0., true), "0:01");
        assert_eq!(tooltip(&lines, 12., 0., true), "0:12 / 歌词");
        assert_eq!(tooltip(&lines, 12., 0., false), "0:12");
        assert_eq!(tooltip(&lines, 4., 1., true), "0:04 / 歌词");
        assert_eq!(tooltip(&lines, 5., -1., true), "0:05");
    }
}
