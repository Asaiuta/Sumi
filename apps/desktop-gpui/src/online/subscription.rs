//! A confirmed write wins over any detail read started before its acknowledgement.
use super::data::{Detail, DetailRoute};
#[derive(Default)]
pub(super) struct Projection {
    revision: u64,
    confirmed: Option<(DetailRoute, bool)>,
}
impl Projection {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn confirm(&mut self, route: DetailRoute, selected: bool) {
        self.revision += 1;
        self.confirmed = Some((route, selected));
    }
    pub fn merge(&self, read_revision: u64, route: DetailRoute, detail: &mut Detail) {
        if read_revision != self.revision
            && let Some((written, selected)) = self.confirmed
            && written.same_collection(route)
        {
            detail.subscribed = Some(selected);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::online::data::CollectionKind;
    use sumi_app::application::catalog::{CatalogCollection, CollectionId, Provider};

    fn detail(id: u64) -> Detail {
        Detail {
            collection: CatalogCollection {
                id: CollectionId::new(
                    Provider::Ncm,
                    sumi_app::application::catalog::CollectionKind::Playlist,
                    id.to_string(),
                )
                .unwrap(),
                title: "fixture".into(),
                related_artists: Vec::new(),
                artwork_url: None,
                track_count: None,
                album_count: None,
            },
            description: String::new(),
            tracks: Vec::new(),
            discs: Default::default(),
            creator_id: None,
            favorite: false,
            account: None,
            albums: Vec::new(),
            missing: Vec::new(),
            next_offset: 0,
            more: false,
            albums_offset: 0,
            more_albums: false,
            subscribed: None,
            track_query: None,
            track_continuation: None,
            albums_query: None,
            albums_continuation: None,
        }
    }

    #[test]
    fn old_detail_cannot_undo_a_confirmed_subscription() {
        let route = DetailRoute {
            kind: CollectionKind::Playlist,
            id: 7,
            albums: false,
        };
        let mut state = Projection::default();
        let read = state.revision();
        let mut detail = detail(7);
        state.confirm(route, true);
        state.merge(read, route, &mut detail);
        assert_eq!(detail.subscribed, Some(true));
        let read = state.revision();
        state.confirm(route, false);
        state.merge(read, route, &mut detail);
        assert_eq!(detail.subscribed, Some(false));
        // Fresh reads retain their result; unrelated collection writes cannot leak.
        detail.subscribed = Some(true);
        state.merge(state.revision(), route, &mut detail);
        assert_eq!(detail.subscribed, Some(true));
        state.confirm(DetailRoute { id: 8, ..route }, false);
        state.merge(read, route, &mut detail);
        assert_eq!(detail.subscribed, Some(true));
    }
}
