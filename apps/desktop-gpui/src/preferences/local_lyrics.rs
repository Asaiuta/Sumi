use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLyricLibrary {
    pub enabled: bool,
    pub directories: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirectoryAddition {
    pub added: usize,
    pub duplicates: usize,
    pub invalid: usize,
    pub over_capacity: usize,
}

impl LocalLyricLibrary {
    pub fn normalize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.directories.retain_mut(|path| {
            let Some((normalized, key)) = normalize_directory(path) else {
                return false;
            };
            *path = normalized;
            seen.insert(key)
        });
        self.directories
            .truncate(sumi_application::application::assets::MAX_LOCAL_LYRIC_DIRECTORIES);
    }

    pub fn add_directories(
        &mut self,
        directories: impl IntoIterator<Item = String>,
    ) -> DirectoryAddition {
        use std::collections::HashSet;

        self.normalize();
        let mut seen: HashSet<_> = self
            .directories
            .iter()
            .filter_map(|path| normalize_directory(path).map(|(_, key)| key))
            .collect();
        let mut result = DirectoryAddition::default();
        let max = sumi_application::application::assets::MAX_LOCAL_LYRIC_DIRECTORIES;

        for path in directories {
            let Some((path, key)) = normalize_directory(&path) else {
                result.invalid += 1;
                continue;
            };
            if !seen.insert(key) {
                result.duplicates += 1;
                continue;
            }
            if self.directories.len() >= max {
                result.over_capacity += 1;
                continue;
            }
            self.directories.push(path);
            result.added += 1;
        }

        result
    }
}

fn normalize_directory(path: &str) -> Option<(String, String)> {
    let path = path.trim();
    if path.is_empty() || path.len() > 4096 || path.contains("://") {
        return None;
    }

    let normalized = path.to_owned();
    let key = path.replace('\\', "/");
    #[cfg(windows)]
    let key = key.to_lowercase();
    let key = key.trim_end_matches('/').to_owned();
    Some((normalized, key))
}

#[cfg(test)]
mod tests {
    #[test]
    fn persists_multiple_directories_and_normalizes_bounded_input() {
        let mut preferences = super::super::Preferences::default();
        preferences.local_lyrics.enabled = true;
        preferences.local_lyrics.directories = vec![
            " D:/Lyrics ".into(),
            "D:/Lyrics/".into(),
            "D:/More".into(),
            "https://example.com".into(),
            "".into(),
        ];
        preferences.normalize();
        assert_eq!(
            preferences.local_lyrics.directories,
            ["D:/Lyrics", "D:/More"]
        );
        let saved = serde_json::to_vec(&preferences).unwrap();
        let restored: super::super::Preferences = serde_json::from_slice(&saved).unwrap();
        assert!(restored.local_lyrics.enabled);
        assert_eq!(
            restored.local_lyrics.directories,
            preferences.local_lyrics.directories
        );
        assert!(!super::super::Preferences::default().local_lyrics.enabled);
        assert!(serde_json::from_str::<super::super::Preferences>("{}").is_err());
    }

    #[test]
    fn adding_selected_directories_keeps_unique_valid_entries_within_capacity() {
        let mut library = super::LocalLyricLibrary {
            enabled: true,
            directories: (0..15)
                .map(|index| format!("D:/Existing{index:02}"))
                .collect(),
        };
        let selected = [
            "D:\\Existing00\\".to_owned(),
            " D:/New ".to_owned(),
            "D:\\New\\".to_owned(),
            String::new(),
            "   ".to_owned(),
            "x".repeat(4097),
            "https://example.com/lyrics".to_owned(),
            "D:/OverflowA".to_owned(),
            "D:/OverflowB".to_owned(),
        ];

        let result = library.add_directories(selected);

        let mut expected: Vec<_> = (0..15)
            .map(|index| format!("D:/Existing{index:02}"))
            .collect();
        expected.push("D:/New".to_owned());
        assert_eq!(result.added, 1);
        assert_eq!(result.duplicates, 2);
        assert_eq!(result.invalid, 4);
        assert_eq!(result.over_capacity, 2);
        assert_eq!(library.directories, expected);
    }
}
