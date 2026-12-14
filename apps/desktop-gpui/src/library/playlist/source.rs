use crate::{
    i18n::Message, latest_request::LatestRequest, playlists::data, service_adapter::Catalog,
};
use gpui_kit::{Context, EventEmitter, Task};
use std::sync::Arc;
use sumi_application::application::AppServices;

#[derive(Clone, Default)]
pub(in crate::library) struct Snapshot {
    pub detail: Option<Arc<data::Detail>>,
    pub error: Option<Message>,
    pub loading: bool,
    pub index: Arc<crate::track_filter::SearchIndex>,
    pub duration: f64,
}

impl Snapshot {
    fn project(&mut self, catalog: &Catalog) {
        let order = self
            .detail
            .as_ref()
            .map_or_else(Vec::new, |detail| detail.order(&catalog.collections));
        self.duration = order
            .iter()
            .filter_map(|&i| catalog.library.tracks[i].duration_secs)
            .sum();
        self.index = Arc::new(catalog.collections.search.in_order(order));
    }
}

pub(in crate::library) struct Changed(pub Arc<Snapshot>);

pub(in crate::library) struct Source {
    app: AppServices,
    catalog: Arc<Catalog>,
    snapshot: Arc<Snapshot>,
    lane: LatestRequest<String>,
    task: Option<Task<()>>,
}

impl EventEmitter<Changed> for Source {}

impl Source {
    pub fn new(app: AppServices) -> Self {
        Self {
            app,
            catalog: Arc::default(),
            snapshot: Arc::default(),
            lane: LatestRequest::default(),
            task: None,
        }
    }

    pub fn reset(&mut self) {
        self.lane.invalidate();
        self.snapshot = Arc::default();
        self.catalog = Arc::default();
    }

    pub fn set_catalog(&mut self, catalog: Arc<Catalog>) {
        if !Arc::ptr_eq(&self.catalog.library, &catalog.library)
            || !Arc::ptr_eq(&self.catalog.collections, &catalog.collections)
        {
            self.catalog = catalog;
            Arc::make_mut(&mut self.snapshot).project(&self.catalog);
        } else {
            self.catalog = catalog;
        }
    }

    pub fn snapshot(&self) -> &Arc<Snapshot> {
        &self.snapshot
    }

    pub fn load(&mut self, id: String, cx: &mut Context<Self>) {
        self.lane.replace(id);
        let snapshot = Arc::make_mut(&mut self.snapshot);
        snapshot.error = None;
        snapshot.loading = true;
        cx.emit(Changed(self.snapshot.clone()));
        self.pump(cx);
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, id)) = self.lane.start() else {
            return;
        };
        let app = self.app.clone();
        let work = cx.background_executor().spawn(async move {
            data::detail(&app, &id)
                .await
                .map_err(|error| crate::i18n::error(&error))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if this.lane.finish(generation) {
                    let snapshot = Arc::make_mut(&mut this.snapshot);
                    snapshot.loading = false;
                    match result {
                        Ok(detail) => {
                            snapshot.detail = Some(Arc::new(detail));
                            snapshot.error = None;
                            snapshot.project(&this.catalog);
                        }
                        Err(error) => snapshot.error = Some(error),
                    }
                    cx.emit(Changed(this.snapshot.clone()));
                }
                this.pump(cx);
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog(tracks: Vec<crate::local_catalog::Track>) -> Catalog {
        let mut library = crate::local_catalog::empty_library();
        library.tracks = tracks.into();
        Catalog {
            collections: Arc::new(crate::local_catalog::Collections::build(&library)),
            library: Arc::new(library),
            ..Catalog::default()
        }
    }

    #[test]
    fn playlist_projection_reconciles_order_duration_and_removed_catalog_rows() {
        let mut first = crate::local_catalog::test_support::track(1, "a", "a.wav");
        first.duration_secs = Some(10.);
        let mut second = crate::local_catalog::test_support::track(2, "b", "b.wav");
        second.duration_secs = Some(20.);
        let detail = data::Detail {
            playlist: data::Playlist {
                playlist_id: "one".into(),
                name: "Playlist".into(),
                track_count: 0,
                cover_media_id: None,
                cover_url: None,
                description: None,
                favorite: false,
                updated_at_epoch_secs: 0,
            },
            ids: Arc::new(vec!["b".into(), "removed".into(), "a".into()]),
        };
        let mut snapshot = Snapshot {
            detail: Some(Arc::new(detail)),
            ..Snapshot::default()
        };
        snapshot.project(&catalog(vec![first.clone(), second.clone()]));
        assert_eq!(
            snapshot
                .index
                .sorted_order(crate::track_sort::Sort::default()),
            [1, 0]
        );
        assert_eq!(snapshot.duration, 30.);
        snapshot.project(&catalog(vec![second, first.clone()]));
        assert_eq!(
            snapshot
                .index
                .sorted_order(crate::track_sort::Sort::default()),
            [0, 1]
        );
        assert_eq!(snapshot.duration, 30.);
        snapshot.project(&catalog(vec![first]));
        assert_eq!(
            snapshot
                .index
                .sorted_order(crate::track_sort::Sort::default()),
            [0]
        );
        assert_eq!(snapshot.duration, 10.);
        snapshot.detail = None;
        snapshot.project(&catalog(vec![]));
        assert!(
            snapshot
                .index
                .sorted_order(crate::track_sort::Sort::default())
                .is_empty()
        );
        assert_eq!(snapshot.duration, 0.);
    }
}
