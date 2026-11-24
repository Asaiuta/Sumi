use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalLyricLibrary {
    pub enabled: bool,
    pub directories: Vec<String>,
}
impl LocalLyricLibrary {
    pub fn normalize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.directories.retain_mut(|path| {
            *path = path.trim().to_owned();
            if path.is_empty() || path.len() > 4096 || path.contains("://") {
                return false;
            }
            let key = path.replace('\\', "/");
            #[cfg(windows)]
            let key = key.to_lowercase();
            seen.insert(key.trim_end_matches('/').to_owned())
        });
        self.directories
            .truncate(sumi_app::application::assets::MAX_LOCAL_LYRIC_DIRECTORIES);
    }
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
        assert!(
            !serde_json::from_str::<super::super::Preferences>("{}")
                .unwrap()
                .local_lyrics
                .enabled
        );
    }
}
