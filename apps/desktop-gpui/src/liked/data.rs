use anyhow::Result;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use sumi_application::{
    TrackId,
    application::{AppServices, catalog::CatalogTrack},
};
pub async fn load(
    app: &AppServices,
    account: (u64, u64),
    ids: &[TrackId],
    known: Arc<Vec<Arc<CatalogTrack>>>,
    generation: u64,
    current: &Arc<AtomicU64>,
) -> Result<Option<Vec<Arc<CatalogTrack>>>> {
    let mut rows: Rows = known
        .iter()
        .cloned()
        .map(|track| (track.id, track))
        .collect();
    let missing = missing_ids(ids, &rows);
    for batch in missing.chunks(200) {
        if current.load(Ordering::Acquire) != generation {
            return Ok(None);
        }
        rows.extend(
            app.ncm_catalog()
                .account_song_details(account, batch.to_vec())?
                .result()
                .await?
                .into_iter()
                .map(|track| (track.id, Arc::new(track))),
        );
    }
    Ok((current.load(Ordering::Acquire) == generation).then(|| ordered_rows(ids, rows)))
}

type Rows = std::collections::HashMap<TrackId, Arc<CatalogTrack>>;

fn ordered_rows(ids: &[TrackId], mut rows: Rows) -> Vec<Arc<CatalogTrack>> {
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
    fn track(id: u64) -> CatalogTrack {
        CatalogTrack::unresolved(TrackId::Ncm(id))
    }
    #[test]
    fn like_delta_only_fetches_insertions_and_preserves_new_order() {
        let known = [1, 2, 3].map(|id| Arc::new(track(id)));
        let mut rows: Rows = known
            .iter()
            .cloned()
            .map(|track| (track.id, track))
            .collect();
        let ids = [3, 4, 1].map(TrackId::Ncm);
        assert_eq!(missing_ids(&ids, &rows), vec![TrackId::Ncm(4)]);
        rows.insert(TrackId::Ncm(4), Arc::new(track(4)));
        let ordered = ordered_rows(&ids, rows);
        assert!(Arc::ptr_eq(&ordered[0], &known[2]));
        assert!(Arc::ptr_eq(&ordered[2], &known[0]));
        assert_eq!(
            ordered.iter().map(|track| track.id).collect::<Vec<_>>(),
            ids
        );
    }
}
