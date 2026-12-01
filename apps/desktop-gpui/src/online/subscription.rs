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
            if let Some(ncm) = &mut detail.ncm {
                ncm.subscribed = Some(selected);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::online::data::CollectionKind;
    use sumi_application::application::catalog::{CatalogCollection, CollectionId, Provider};

    fn detail(id: u64) -> Detail {
        Detail {
            collection: CatalogCollection {
                id: CollectionId::new(
                    Provider::Ncm,
                    sumi_application::application::catalog::CollectionKind::Playlist,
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
            ncm: Some(super::super::data::NcmDetailState {
                discs: Default::default(),
                creator_id: None,
                favorite: false,
                account: None,
                subscribed: None,
            }),
            albums: Vec::new(),
            track_pages: super::super::data::Pager::Complete,
            album_pages: super::super::data::Pager::Complete,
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
        assert_eq!(detail.ncm.as_ref().unwrap().subscribed, Some(true));
        let read = state.revision();
        state.confirm(route, false);
        state.merge(read, route, &mut detail);
        assert_eq!(detail.ncm.as_ref().unwrap().subscribed, Some(false));
        // Fresh reads retain their result; unrelated collection writes cannot leak.
        detail.ncm.as_mut().unwrap().subscribed = Some(true);
        state.merge(state.revision(), route, &mut detail);
        assert_eq!(detail.ncm.as_ref().unwrap().subscribed, Some(true));
        state.confirm(DetailRoute { id: 8, ..route }, false);
        state.merge(read, route, &mut detail);
        assert_eq!(detail.ncm.as_ref().unwrap().subscribed, Some(true));
    }
}
