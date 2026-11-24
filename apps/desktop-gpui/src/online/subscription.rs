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
    #[test]
    fn old_detail_cannot_undo_a_confirmed_subscription() {
        let route = DetailRoute {
            kind: CollectionKind::Playlist,
            id: 7,
            albums: false,
        };
        let mut state = Projection::default();
        let read = state.revision();
        let domain = sumi_app::application::ncm::collection::parse(route.into(), &serde_json::json!({"code":200,"playlist":{"id":7,"name":"fixture","tracks":[],"subscribed":false}})).unwrap();
        let mut detail = Detail::from(domain);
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
