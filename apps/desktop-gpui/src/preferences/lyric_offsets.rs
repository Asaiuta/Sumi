//! Track-specific display timing, kept separate from the service playback clock.
use crate::service_adapter::state::Playback;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LyricOffsets(Vec<(String, i32)>);
impl LyricOffsets {
    pub fn get(&self, playback: &Playback) -> i32 {
        // Read on every lyric frame: match keys in place instead of formatting one.
        self.0
            .iter()
            .find(|(key, _)| match playback.track_id {
                Some(id) => {
                    key.split_once(':').and_then(|(provider, id)| {
                        sumi_application::TrackId::from_parts(provider, id)
                    }) == Some(id)
                }
                None => playback.media_id.as_ref().or(playback.file_path.as_ref()) == Some(key),
            })
            .map(|(_, value)| *value)
            .unwrap_or(0)
    }
    pub fn set(&mut self, playback: &Playback, offset: i32) {
        let Some(id) = identity(playback) else {
            return;
        };
        self.0.retain(|(key, _)| *key != id);
        if offset != 0 {
            self.0.push((id, offset.clamp(-600_000, 600_000)));
        }
        self.normalize();
    }
    pub fn normalize(&mut self) {
        // Normalize persisted input too: newest duplicate wins, and escaped key
        // bytes count against the JSON store's budget.
        let mut seen = std::collections::HashSet::new();
        let mut bytes = 0;
        self.0.reverse();
        self.0.retain_mut(|(id, offset)| {
            let cost = serde_json::to_string(id).map_or(usize::MAX, |s| s.len().saturating_add(16));
            if id.is_empty()
                || *offset == 0
                || seen.len() >= 64
                || cost > 24 * 1024 - bytes
                || seen.contains(id)
            {
                return false;
            }
            *offset = (*offset).clamp(-600_000, 600_000);
            bytes += cost;
            seen.insert(id.clone());
            true
        });
        self.0.reverse();
    }
}
fn identity(playback: &Playback) -> Option<String> {
    playback
        .track_id
        .map(|id| id.to_string())
        .or_else(|| playback.media_id.clone())
        .or_else(|| playback.file_path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_application::TrackId;
    #[test]
    fn offsets_follow_track_identity_reset_and_bound_storage() {
        let mut offsets = LyricOffsets::default();
        let mut playback = Playback {
            track_id: Some(TrackId::Ncm(7)),
            file_path: Some("expired-url".into()),
            ..Default::default()
        };
        offsets.set(&playback, 500);
        playback.file_path = Some("renewed-url".into());
        assert_eq!(offsets.get(&playback), 500);
        playback.track_id = Some(TrackId::Ncm(8));
        assert_eq!(offsets.get(&playback), 0);
        assert_eq!(offsets.0[0].0, "ncm:7");
        for id in 1..=100 {
            playback.track_id = Some(TrackId::Ncm(id));
            offsets.set(&playback, 700_000);
        }
        assert_eq!(offsets.0.len(), 64);
        assert_eq!(offsets.get(&playback), 600_000);
        offsets.set(&playback, 0);
        assert_eq!(offsets.get(&playback), 0);
    }
}
