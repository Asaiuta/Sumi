//! Playback metadata lookups shared by the streaming load path.

use crate::loudness_db::LoudnessDatabase;

use super::MediaSourceAccess;
use super::state::CachedLoudness;

pub(super) fn cached_loudness_from_db(
    db: Option<&LoudnessDatabase>,
    path: &str,
    source_access: &MediaSourceAccess,
) -> Option<CachedLoudness> {
    let db = db?;
    let identity = match source_access.loudness_identity(path) {
        Ok(identity) => identity,
        Err(error) => {
            log::warn!("Loudness cache identity failed for '{}': {}", path, error);
            return None;
        }
    };
    match db.get_fresh(&identity) {
        Ok(Some(track)) => {
            let cached = CachedLoudness::from_track(&track);
            if cached.is_some() {
                log::info!("Using cached loudness for playback: {}", path);
            }
            cached
        }
        Ok(None) => None,
        Err(error) => {
            log::warn!("Loudness cache lookup failed for '{}': {}", path, error);
            None
        }
    }
}
