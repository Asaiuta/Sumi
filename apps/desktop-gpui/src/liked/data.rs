use crate::ncm::Entry;
use anyhow::Result;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use sumi_app::{TrackId, application::AppServices};
pub async fn load(
    app: &AppServices,
    user: u64,
    ids: &[TrackId],
    known: Arc<Vec<Arc<Entry>>>,
    generation: u64,
    current: &Arc<AtomicU64>,
) -> Result<Option<Vec<Arc<Entry>>>> {
    let mut rows: Rows = known.iter().cloned().filter_map(keyed).collect();
    let missing = missing_ids(ids, &rows);
    for batch in missing.chunks(200) {
        if current.load(Ordering::Acquire) != generation {
            return Ok(None);
        }
        rows.extend(
            app.ncm()
                .account_song_details(user, batch.to_vec())?
                .result()
                .await?
                .into_iter()
                .map(Arc::new)
                .filter_map(keyed),
        );
    }
    Ok((current.load(Ordering::Acquire) == generation).then(|| ordered_rows(ids, rows)))
}

type Rows = std::collections::HashMap<TrackId, Arc<Entry>>;

fn keyed(entry: Arc<Entry>) -> Option<(TrackId, Arc<Entry>)> {
    Some((entry.id.track()?, entry))
}

fn ordered_rows(ids: &[TrackId], mut rows: Rows) -> Vec<Arc<Entry>> {
    ids.iter().filter_map(|id| rows.remove(id)).collect()
}

fn missing_ids(ids: &[TrackId], rows: &Rows) -> Vec<TrackId> {
    ids.iter()
        .copied()
        .filter(|id| !rows.contains_key(id))
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn entry(id: u64) -> Entry {
        Entry {
            id: crate::ncm::Id::Track(TrackId::Ncm(id)),
            kind: crate::ncm::Kind::Song,
            name: id.to_string(),
            artist: String::new(),
            album: String::new(),
            cover: None,
            duration: 1.,
            quality: None,
            download_max_level: None,
            provider_metadata: sumi_app::application::catalog::ProviderTrackMetadata::Ncm,
            vip: false,
            cloud: false,
            alias: String::new(),
            artists: vec![],
            album_id: None,
            track_count: None,
        }
    }
    #[test]
    fn like_delta_only_fetches_insertions_and_preserves_new_order() {
        let known = [1, 2, 3].map(|id| Arc::new(entry(id)));
        let mut rows: Rows = known.iter().cloned().filter_map(keyed).collect();
        let ids = [3, 4, 1].map(TrackId::Ncm);
        assert_eq!(missing_ids(&ids, &rows), vec![TrackId::Ncm(4)]);
        rows.extend(keyed(Arc::new(entry(4))));
        let ordered = ordered_rows(&ids, rows);
        assert!(Arc::ptr_eq(&ordered[0], &known[2]));
        assert!(Arc::ptr_eq(&ordered[2], &known[0]));
        assert_eq!(
            ordered
                .iter()
                .filter_map(|entry| entry.id.track())
                .collect::<Vec<_>>(),
            ids
        );
    }
}
