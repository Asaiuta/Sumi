//! Bounded candidates and matching policy, independent of the editor and network.
use sumi_application::application::catalog::CatalogTrack;

pub(super) struct MatchTarget {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Option<f64>,
}
impl MatchTarget {
    pub fn query(&self) -> String {
        format!("{} {}", self.title, self.artist).trim().to_owned()
    }
    pub fn candidates(&self, mut tracks: Vec<CatalogTrack>) -> Vec<Candidate> {
        const MAX_CANDIDATES: usize = 10;
        tracks.sort_by_cached_key(|track| rank(track, self));
        tracks
            .into_iter()
            .filter_map(Candidate::from_track)
            .take(MAX_CANDIDATES)
            .collect()
    }
}

#[derive(Clone)]
pub(in crate::metadata_editor) struct Candidate {
    pub(super) id: sumi_application::TrackId,
    pub(super) name: String,
    pub(super) artist: String,
    pub(super) album: String,
    pub(super) cover: Option<String>,
    pub(super) duration: f64,
}

impl Candidate {
    pub(super) fn from_track(track: CatalogTrack) -> Option<Self> {
        let artist = track.artist_names();
        let album = track.album_name().to_owned();
        if [&track.title, &artist, &album]
            .iter()
            .any(|v| v.len() > 4096)
            || track.artwork_url.as_ref().is_some_and(|v| v.len() > 8192)
        {
            return None;
        }
        Some(Self {
            id: track.id,
            name: track.title,
            artist,
            album,
            cover: track.artwork_url,
            duration: track.duration_secs.unwrap_or_default(),
        })
    }
}

fn normalize(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace() && !"、&;，,/|()·・-_'\"`~!?？！.。".contains(*c))
        .collect()
}
pub(super) fn duration_mismatch(local: Option<f64>, remote: f64) -> bool {
    local.is_some_and(|local| local > 0. && remote > 0. && (local - remote).abs() > 20.)
}
fn rank(track: &CatalogTrack, target: &MatchTarget) -> (bool, std::cmp::Reverse<u32>) {
    let mut score = 0;
    let artist = track.artist_names();
    for (index, candidate) in [track.title.as_str(), artist.as_str(), track.album_name()]
        .into_iter()
        .enumerate()
    {
        let target = normalize([&target.title, &target.artist, &target.album][index]);
        let candidate = normalize(candidate);
        if target.is_empty() || candidate.is_empty() {
            continue;
        }
        if target == candidate {
            score += [10, 5, 2][index];
        } else if index < 2 && (target.contains(&candidate) || candidate.contains(&target)) {
            score += [4, 2][index];
        }
    }
    let remote_duration = track.duration_secs.unwrap_or_default();
    if target.duration.is_some_and(|local| {
        local > 0. && remote_duration > 0. && (local - remote_duration).abs() <= 5.
    }) {
        score += 3;
    }
    (
        duration_mismatch(target.duration, remote_duration),
        std::cmp::Reverse(score),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_application::{
        TrackId,
        application::catalog::{CatalogTrack, CollectionReference},
    };

    #[test]
    fn matching_penalizes_wrong_versions_without_automatically_selecting_them() {
        let mut exact = CatalogTrack::unresolved(TrackId::Ncm(1));
        exact.title = "Title".into();
        exact.artists = vec![CollectionReference {
            id: None,
            name: "Artist".into(),
        }];
        exact.album = Some(CollectionReference {
            id: None,
            name: "Album".into(),
        });
        exact.duration_secs = Some(180.);
        let target = MatchTarget {
            title: "Title".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration: Some(180.),
        };
        let mut wrong_version = exact.clone();
        wrong_version.duration_secs = Some(240.);
        assert!(rank(&exact, &target) < rank(&wrong_version, &target));
        assert!(!duration_mismatch(None, 240.));
        assert!(!duration_mismatch(Some(0.), 240.));
        assert_eq!(normalize(" Artist / 名称 (Live) "), "artist名称live");
    }
}
