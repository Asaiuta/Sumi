mod drag;
mod row;
mod view;

use crate::assets::Icon;
use crate::controls::{standard, tint};
use crate::theme::tokens;
use crate::{
    menu::{ContextMenuExt, MenuItem},
    service_adapter::{
        Client, Command,
        state::{Playback, Snapshot},
    },
    theme::circle,
};
use gpui_kit::base::{
    AutoScroll, VirtualListScrollHandle,
    motion::{self, Presence},
    v_virtual_list,
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::{rc::Rc, sync::Arc};
use sumi_application::app_database::QueueEntryRecord;

fn entry_label(entry: &QueueEntryRecord) -> String {
    entry
        .title
        .as_ref()
        .filter(|title| !title.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| match &entry.source {
            sumi_application::app_database::QueueEntrySource::Path { path, .. } => {
                path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
            }
            sumi_application::app_database::QueueEntrySource::OnlinePending { online } => {
                online.track_id.to_string()
            }
        })
}

pub(crate) fn entry_is_current(entry: &QueueEntryRecord, playback: &Playback) -> bool {
    playback.current_queue_entry_id == Some(entry.entry_id)
}

#[derive(Clone, Debug)]
struct QueueDrag {
    source: gpui::EntityId,
    entry_id: i64,
    label: String,
}

pub struct Closed;
#[derive(Default)]
struct RowInteraction {
    hovered: bool,
    pressed: bool,
}
pub struct QueueView {
    client: Arc<Client>,
    snapshot: Arc<Snapshot>,
    scroll: VirtualListScrollHandle,
    row_sizes: Rc<Vec<Size<Pixels>>>,
    list_shape: (usize, bool),
    focus: FocusHandle,
    confirm_focus: FocusHandle,
    confirm_clear: bool,
    drag: drag::State,
    open: bool,
    full: bool,
    ink: u32,
    cover_revision: u64,
    _updates: Task<()>,
}
impl EventEmitter<Closed> for QueueView {}
impl Focusable for QueueView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl QueueView {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client
            .updates
            .subscribe(crate::updates::QUEUE | crate::updates::TRACK | crate::updates::COVERS);
        let updates_task = crate::updates::observe(updates, cx, |this, cx| {
            if !this.open {
                return;
            }
            let snapshot = this.client.state.snapshot();
            let revision = this.client.covers.revision();
            let mut changed = revision != this.cover_revision;
            this.cover_revision = revision;
            changed |= !Arc::ptr_eq(&snapshot.catalog.queue, &this.snapshot.catalog.queue);
            changed |=
                !crate::player::same_presentation(&this.snapshot.playback, &snapshot.playback);
            changed |= this.snapshot.playback.current_queue_entry_id
                != snapshot.playback.current_queue_entry_id;
            this.snapshot = snapshot;
            if changed {
                cx.notify();
            }
        });
        Self {
            client: client.clone(),
            snapshot: client.state.snapshot(),
            scroll: VirtualListScrollHandle::new(),
            row_sizes: Rc::new(Vec::new()),
            list_shape: (0, false),
            focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
            confirm_clear: false,
            drag: drag::State::default(),
            open: false,
            full: false,
            ink: tokens::player::QUEUE_INK,
            cover_revision: 0,
            _updates: updates_task,
        }
    }
    pub fn configure(&mut self, open: bool, full: bool, ink: u32, cx: &mut Context<Self>) {
        if self.open != open || self.full != full || self.ink != ink {
            if !open || self.full != full {
                self.drag.finish();
            }
            if open && !self.open {
                self.snapshot = self.client.state.snapshot();
                self.cover_revision = self.client.covers.revision();
                let current = self
                    .snapshot
                    .catalog
                    .queue
                    .iter()
                    .position(|entry| entry_is_current(entry, &self.snapshot.playback))
                    .unwrap_or(0);
                self.scroll
                    .scroll_to_item(current + usize::from(full), ScrollStrategy::Center);
            }
            self.open = open;
            self.full = full;
            self.ink = ink;
            cx.notify();
        }
    }
    fn drag_gap(&self, position: Point<Pixels>, bounds: Bounds<Pixels>) -> usize {
        let row_height = if self.full { 72. } else { 56. };
        let leading_spacer = if self.full { 32. } else { 0. };
        crate::list_drag::gap(
            position,
            bounds,
            self.scroll.offset().y,
            leading_spacer,
            row_height,
            self.snapshot.catalog.queue.len(),
        )
    }
    fn drag_move(&mut self, event: &DragMoveEvent<QueueDrag>, cx: &mut Context<Self>) {
        let dragged = event.drag(cx);
        if dragged.source != cx.entity_id() {
            return;
        }
        let dragged_entry_id = dragged.entry_id;
        let position = event.event.position;
        let bounds = event.bounds;
        let gap = self.drag_gap(position, bounds);
        if self.drag.record(dragged_entry_id, gap, bounds, position) {
            cx.notify();
        }
        let delta = AutoScroll::compute_delta(position.y, bounds);
        self.drag.auto.set(delta, cx, |delta, this, cx| {
            let offset = this.scroll.offset();
            let max_offset = this.scroll.max_offset();
            this.scroll.set_offset(point(
                offset.x,
                crate::list_drag::scroll_offset(offset.y, delta, max_offset.y),
            ));
            if let (Some(position), Some(session)) =
                (this.drag.auto.last_drag_position, this.drag.session)
            {
                let gap = this.drag_gap(position, session.bounds);
                if this
                    .drag
                    .record(session.entry_id, gap, session.bounds, position)
                {
                    cx.notify();
                }
            }
        });
    }
    fn drop_entry(&mut self, dragged: &QueueDrag, cx: &mut Context<Self>) {
        let session = self.drag.finish();
        if dragged.source != cx.entity_id() {
            cx.notify();
            return;
        }
        let Some(session) = session.filter(|session| session.entry_id == dragged.entry_id) else {
            return;
        };
        let gap = session.gap;
        let Some(source_index) = self
            .snapshot
            .catalog
            .queue
            .iter()
            .position(|entry| entry.entry_id == dragged.entry_id)
        else {
            return;
        };
        let gap = gap.min(self.snapshot.catalog.queue.len());
        if gap == source_index || gap == source_index + 1 {
            cx.notify();
            return;
        }
        let placement = self
            .snapshot
            .catalog
            .queue
            .get(gap)
            .map(|entry| sumi_application::app_database::QueueMovePlacement::Before(entry.entry_id))
            .unwrap_or(sumi_application::app_database::QueueMovePlacement::End);
        self.client.send(Command::MoveQueue {
            entry_id: dragged.entry_id,
            placement,
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::entry_is_current;
    use crate::service_adapter::state::Playback;
    use sumi_application::app_database::{
        QueueEntryRecord, QueueEntrySource, QueueEntryStatus, QueueSourceAccess,
    };

    #[test]
    fn current_queue_row_uses_the_accepted_occurrence_identity() {
        let row = |entry_id| QueueEntryRecord {
            source: QueueEntrySource::Path {
                path: "same.wav".into(),
                access: QueueSourceAccess::Public,
                online: None,
            },
            queue_id: "active".into(),
            entry_id,
            position_index: entry_id,
            shuffle_index: None,
            media_id: Some("same".into()),
            status: QueueEntryStatus::Playing,
            added_at_epoch_secs: 0,
            updated_at_epoch_secs: 0,
            title: None,
            artist: None,
            album: None,
            duration_secs: None,
            has_cover_art: false,
            external_artwork_url: None,
        };
        let first = row(11);
        let second = row(12);
        let mut playback = Playback {
            current_queue_entry_id: Some(11),
            ..Playback::default()
        };

        assert!(entry_is_current(&first, &playback));
        assert!(!entry_is_current(&second, &playback));

        playback.current_queue_entry_id = Some(12);
        assert!(!entry_is_current(&first, &playback));
        assert!(entry_is_current(&second, &playback));
    }
}
