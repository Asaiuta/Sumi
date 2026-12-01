//! Pure title and artist matching shared by provider lookup adapters.
pub(crate) struct MetadataMatch {
    title: String,
    artist: Option<String>,
}

impl MetadataMatch {
    pub(crate) fn new(title: &str, artist: Option<&str>) -> Self {
        Self {
            title: title.to_lowercase(),
            artist: artist.map(str::to_lowercase),
        }
    }

    pub(crate) fn score(
        &self,
        candidate_title: Option<&str>,
        candidate_artist: Option<&str>,
    ) -> i32 {
        let mut score = candidate_title.map_or(0, |candidate| {
            let candidate = candidate.to_lowercase();
            if candidate == self.title {
                4
            } else if candidate.contains(&self.title) || self.title.contains(&candidate) {
                2
            } else {
                0
            }
        });
        if let (Some(artist), Some(candidate_artist)) = (self.artist.as_deref(), candidate_artist) {
            let artist = artist.to_lowercase();
            let candidate_artist = candidate_artist.to_lowercase();
            if candidate_artist.contains(&artist) || artist.contains(&candidate_artist) {
                score += 1;
            }
        }
        score
    }
}
