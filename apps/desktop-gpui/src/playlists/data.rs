//! Playlist identities and ordering shared by the sidebar, picker and detail view.
use anyhow::Result;
use std::collections::HashSet;
use sumi_application::application::AppServices;

#[derive(Clone)]
pub struct Playlist {
    pub playlist_id: String,
    pub name: String,
    pub track_count: usize,
    pub cover_media_id: Option<String>,
    pub cover_url: Option<String>,
    pub description: Option<String>,
    pub favorite: bool,
    pub updated_at_epoch_secs: i64,
}
#[derive(Default)]
pub struct Groups {
    pub owned: Vec<Playlist>,
    pub saved: Vec<Playlist>,
}
impl From<sumi_application::app_database::LocalPlaylistRecord> for Playlist {
    fn from(p: sumi_application::app_database::LocalPlaylistRecord) -> Self {
        Self {
            playlist_id: p.playlist_id,
            name: p.name,
            track_count: p.track_count as usize,
            cover_media_id: p.cover_media_id,
            cover_url: p.cover_external_artwork_url,
            description: p.description,
            favorite: false,
            updated_at_epoch_secs: p.updated_at_epoch_secs as i64,
        }
    }
}
pub async fn list(app: &AppServices, user: Option<u64>) -> Result<Groups> {
    let Some(user) = user else {
        return Ok(Groups {
            owned: app
                .library()
                .playlists()?
                .result()
                .await?
                .into_iter()
                .map(Into::into)
                .collect(),
            saved: vec![],
        });
    };
    let mut groups = Groups::default();
    for p in app
        .ncm_playlists()
        .account_playlists(user)?
        .result()
        .await?
    {
        let creator = p.creator_id;
        let playlist = Playlist {
            playlist_id: p.id.to_string(),
            name: p.name,
            track_count: p.track_count,
            cover_media_id: None,
            cover_url: p.cover_url,
            description: p.description,
            favorite: p.favorite,
            updated_at_epoch_secs: p.updated_at_epoch_secs,
        };
        if creator == user {
            groups.owned.push(playlist);
        } else {
            groups.saved.push(playlist);
        }
    }
    Ok(groups)
}
pub struct Detail {
    pub playlist: Playlist,
    pub ids: std::sync::Arc<Vec<String>>,
}
pub async fn detail(app: &AppServices, id: &str) -> Result<Detail> {
    let value = app.library().playlist(id.to_owned())?.result().await?;
    let mut seen = HashSet::new();
    let ids = value
        .items
        .into_iter()
        .map(|i| i.media_id)
        .filter(|id| seen.insert(id.clone()))
        .collect();
    Ok(Detail {
        playlist: value.playlist.into(),
        ids: std::sync::Arc::new(ids),
    })
}

impl Detail {
    pub fn order(&self, collections: &crate::local_catalog::Collections) -> Vec<usize> {
        self.ids
            .iter()
            .filter_map(|id| collections.media_indices.get(id).copied())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playlist_order_survives_library_reordering_and_filtering() {
        let mut first = crate::local_catalog::test_support::track(1, "a", "a.wav");
        first.title = Some("Night A".into());
        let mut second = crate::local_catalog::test_support::track(2, "b", "b.wav");
        second.title = Some("Day".into());
        let mut third = crate::local_catalog::test_support::track(3, "c", "c.wav");
        third.title = Some("Night C".into());
        let library =
            crate::local_catalog::test_support::library(vec![first, second, third], vec![], vec![]);
        let catalog = crate::service_adapter::Catalog {
            collections: std::sync::Arc::new(crate::local_catalog::Collections::build(&library)),
            library: std::sync::Arc::new(library),
            ..Default::default()
        };
        let detail = Detail {
            playlist: Playlist {
                playlist_id: "mine".into(),
                name: "Mine".into(),
                track_count: 0,
                cover_media_id: None,
                cover_url: None,
                description: None,
                favorite: false,
                updated_at_epoch_secs: 0,
            },
            ids: std::sync::Arc::new(vec!["c".into(), "gone".into(), "b".into(), "a".into()]),
        };
        let index = catalog
            .collections
            .search
            .in_order(detail.order(&catalog.collections));
        assert_eq!(index.matching(""), vec![2, 1, 0]);
        assert_eq!(index.matching("night"), vec![2, 0]);
        assert!(index.matching("absent").is_empty());
    }
}
