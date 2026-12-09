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

// Cross-provider automatic selection requires corroboration beyond a title.
// NCM's ranked search above retains its provider-specific ranking semantics.
pub(crate) fn lyric_candidate_score(
    track: &crate::application::catalog::CatalogTrack,
    title: &str,
    artist: Option<&str>,
    duration_secs: Option<f64>,
) -> Option<u8> {
    let target_title = normalize(title);
    let candidate_title = normalize(&track.title);
    if target_title.is_empty() || candidate_title.is_empty() {
        return None;
    }
    let mut score = if target_title == candidate_title {
        6
    } else if (target_title.contains(&candidate_title) || candidate_title.contains(&target_title))
        && target_title.len().min(candidate_title.len()) * 100
            >= target_title.len().max(candidate_title.len()) * 65
    {
        4
    } else {
        return None;
    };

    if let Some(artist) = artist.map(str::trim).filter(|value| !value.is_empty()) {
        let target_artists: Vec<_> = artist
            .split(['/', ',', ';', '&', '|', '、'])
            .map(normalize)
            .filter(|value| !value.is_empty())
            .collect();
        let matched_artist = track.artists.iter().any(|candidate| {
            let candidate = normalize(&candidate.name);
            target_artists.iter().any(|target| {
                target == &candidate || target.contains(&candidate) || candidate.contains(target)
            })
        });
        if matched_artist {
            score += 3;
        }
    }

    if let (Some(target), Some(candidate)) = (duration_secs, track.duration_secs) {
        let delta = (target - candidate).abs();
        if delta > 6.0 {
            return None;
        }
        score += if delta <= 2.5 { 2 } else { 1 };
    }
    (score >= 7).then_some(score)
}

pub(crate) fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

// AMLL may contain multiple names for the same song; require an exact normalized title.
pub(crate) fn amll_candidate_score(
    music_names: &[String],
    artist_names: &[String],
    title: &str,
    artist: Option<&str>,
) -> Option<u8> {
    let title = normalize(title);
    let title_score = music_names
        .iter()
        .map(|name| normalize(name))
        .map(|name| {
            if name == title {
                6
            } else if !name.is_empty() && (name.contains(&title) || title.contains(&name)) {
                3
            } else {
                0
            }
        })
        .max()
        .unwrap_or_default();
    if title_score < 6 {
        return None;
    }
    if let Some(artist) = artist.map(str::trim).filter(|value| !value.is_empty()) {
        let targets: Vec<_> = artist
            .split(['/', ',', ';', '&', '|', '、'])
            .map(normalize)
            .filter(|value| !value.is_empty())
            .collect();
        let matched = artist_names.iter().map(|name| normalize(name)).any(|name| {
            targets
                .iter()
                .any(|target| target == &name || target.contains(&name) || name.contains(target))
        });
        if !matched {
            return None;
        }
        Some(title_score + 3)
    } else {
        Some(title_score)
    }
}
