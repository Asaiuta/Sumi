use crate::ncm::Entry;
use anyhow::Result;
use lyne_app::application::AppServices;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
pub async fn load(
    app: &AppServices,
    user: u64,
    ids: &[u64],
    known: Vec<Entry>,
    generation: u64,
    current: &Arc<AtomicU64>,
) -> Result<Option<Vec<Entry>>> {
    let mut rows: std::collections::HashMap<u64, Entry> =
        known.into_iter().map(|entry| (entry.id, entry)).collect();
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
                .map(|song| {
                    let entry: Entry = song.into();
                    (entry.id, entry)
                }),
        );
    }
    Ok((current.load(Ordering::Acquire) == generation).then(|| ordered_rows(ids, rows)))
}

fn ordered_rows(ids: &[u64], mut rows: std::collections::HashMap<u64, Entry>) -> Vec<Entry> {
    ids.iter().filter_map(|id| rows.remove(id)).collect()
}

fn missing_ids(ids: &[u64], rows: &std::collections::HashMap<u64, Entry>) -> Vec<u64> {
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
            id,
            kind: crate::ncm::Kind::Song,
            name: id.to_string(),
            artist: String::new(),
            album: String::new(),
            cover: None,
            duration: 1.,
            quality: None,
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
        let mut rows = [(1, entry(1)), (2, entry(2)), (3, entry(3))]
            .into_iter()
            .collect();
        let ids = [3, 4, 1];
        assert_eq!(missing_ids(&ids, &rows), vec![4]);
        rows.insert(4, entry(4));
        assert_eq!(
            ordered_rows(&ids, rows)
                .iter()
                .map(|entry| entry.id)
                .collect::<Vec<_>>(),
            ids
        );
    }
}
