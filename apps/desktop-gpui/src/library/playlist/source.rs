use crate::{i18n::Message, latest_request::LatestRequest, playlists::data};
use gpui_kit::{Context, EventEmitter, Task};
use std::sync::Arc;
use sumi_app::application::AppServices;

#[derive(Clone, Default)]
pub(in crate::library) struct Snapshot {
    pub detail: Option<Arc<data::Detail>>,
    pub error: Option<Message>,
    pub loading: bool,
}

pub(in crate::library) struct Changed(pub Arc<Snapshot>);

pub(in crate::library) struct Source {
    app: AppServices,
    snapshot: Arc<Snapshot>,
    lane: LatestRequest<String>,
    task: Option<Task<()>>,
}

impl EventEmitter<Changed> for Source {}

impl Source {
    pub fn new(app: AppServices) -> Self {
        Self {
            app,
            snapshot: Arc::default(),
            lane: LatestRequest::default(),
            task: None,
        }
    }

    pub fn reset(&mut self) {
        self.lane.invalidate();
        self.snapshot = Arc::default();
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
