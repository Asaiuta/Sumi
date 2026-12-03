use super::*;
use crate::local_catalog::TrackPresentation as _;
use gpui_kit::base::AutoScroll;

#[derive(Clone)]
pub(super) struct Drag {
    source: gpui::EntityId,
    playlist: String,
    media: String,
    expected: Arc<Vec<String>>,
    label: String,
}
#[derive(Default)]
pub(super) struct State {
    pub gap: Option<usize>,
    bounds: Option<Bounds<Pixels>>,
    pub auto: AutoScroll,
}
impl Tracks {
    pub(super) fn draggable(&self, cx: &App) -> bool {
        matches!(self.route, Route::Playlist(_))
            && self.playlist.detail.is_some()
            && self.search.read(cx).value().trim().is_empty()
            && !self.selection.active
            && self.mutation.is_none()
            && !self.playlist.loading
            && crate::track_sort::preference("playlist", false, cx)
                == crate::track_sort::Sort::default()
    }
    pub(super) fn drag_row(
        &self,
        row: Stateful<Div>,
        index: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if !self.draggable(cx) {
            return row;
        }
        let Some(detail) = &self.playlist.detail else {
            return row;
        };
        let Route::Playlist(playlist) = &self.route else {
            return row;
        };
        let track = &self.snapshot.catalog.library.tracks[index];
        let drag = Drag {
            source: cx.entity_id(),
            playlist: playlist.clone(),
            media: track.media_id.clone(),
            expected: detail.ids.clone(),
            label: track.label().into(),
        };
        row.on_drag(drag, |drag, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| crate::list_drag::Preview(drag.label.clone(), FontWeight::NORMAL))
        })
    }
    pub(super) fn drag_move(&mut self, event: &DragMoveEvent<Drag>, cx: &mut Context<Self>) {
        if !self.draggable(cx) || event.drag(cx).source != cx.entity_id() {
            self.drag.auto.stop();
            self.drag.gap = None;
            return;
        }
        let position = event.event.position;
        self.drag.bounds = Some(event.bounds);
        self.drag.auto.last_drag_position = Some(position);
        self.update_gap(position, event.bounds, cx);
        self.drag.auto.set(
            AutoScroll::compute_delta(position.y, event.bounds),
            cx,
            |delta, this, cx| {
                if !this.draggable(cx) {
                    this.drag.auto.stop();
                    this.drag.gap = None;
                    return;
                }
                let scroll = &this.scroll.handle;
                let offset = scroll.offset();
                scroll.set_offset(point(
                    offset.x,
                    crate::list_drag::scroll_offset(offset.y, delta, scroll.max_offset().y),
                ));
                if let (Some(position), Some(bounds)) =
                    (this.drag.auto.last_drag_position, this.drag.bounds)
                {
                    this.update_gap(position, bounds, cx);
                }
            },
        );
    }
    fn update_gap(
        &mut self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let gap = crate::list_drag::gap(
            position,
            bounds,
            self.scroll.handle.offset().y,
            0.,
            crate::track_row::row_height(cx),
            self.visible.len(),
        );
        if self.drag.gap != Some(gap) {
            self.drag.gap = Some(gap);
            cx.notify();
        }
    }
    pub(super) fn drop_track(&mut self, drag: &Drag, cx: &mut Context<Self>) {
        self.drag.auto.stop();
        let gap = self.drag.gap.take();
        if !self.draggable(cx)
            || drag.source != cx.entity_id()
            || self.route != Route::Playlist(drag.playlist.clone())
        {
            return;
        }
        let Some(gap) = gap else {
            return;
        };
        let before = self
            .visible
            .get(gap)
            .map(|&i| self.snapshot.catalog.library.tracks[i].media_id.clone());
        let app = self.client.services.clone();
        let drag = drag.clone();
        let work = cx.background_executor().spawn(async move {
            app.library()
                .move_playlist_item(
                    drag.playlist,
                    drag.media,
                    before,
                    drag.expected.as_ref().clone(),
                )?
                .result()
                .await
        });
        self.mutation = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.mutation = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.emit(Event::ReloadPlaylist);
                cx.notify();
            });
        }));
        cx.notify();
    }
}
