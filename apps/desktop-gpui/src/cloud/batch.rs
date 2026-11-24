use super::*;
use crate::{
    batch_toolbar::{Action, BatchToolbar},
    selection::TrackRef,
};

impl CloudView {
    pub(super) fn summarize_selection(&mut self) {
        let selected = if self.selection.len() == 0 {
            0
        } else {
            self.visible
                .iter()
                .filter(|&i| self.selected(&self.tracks[*i]))
                .count()
        };
        self.selection.summarize(selected);
    }
    pub(super) fn selected(&self, track: &Entry) -> bool {
        track
            .id
            .track()
            .is_some_and(|id| self.selection.contains(id))
    }
    fn selected_ids(&self) -> Vec<sumi_app::TrackId> {
        self.visible
            .iter()
            .filter_map(|i| self.tracks[*i].id.track())
            .filter(|id| self.selection.contains(*id))
            .collect()
    }
    pub(super) fn toggle_row(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.tracks[self.visible[row]].id.track() {
            self.selection.toggle_visible(id);
        }
        cx.notify();
    }
    pub(super) fn batch_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut actions = crate::batch_toolbar::CLOUD_ACTIONS.to_vec();
        if crate::downloads::enabled(cx) {
            actions.push(crate::batch_toolbar::DOWNLOAD);
        }
        BatchToolbar {
            count: self.selection.len(),
            all: self.selection.all_visible(self.visible.len()),
            busy: self.mutation.is_some() || self.prepare.is_some(),
            actions: &actions,
        }
        .render(window, cx, Self::batch_action)
    }
    fn batch_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Download => {
                let tracks = self
                    .visible
                    .iter()
                    .map(|&i| &self.tracks[i])
                    .filter(|entry| self.selected(entry))
                    .filter_map(|entry| crate::downloads::track(&entry.queue_track()))
                    .collect();
                crate::downloads::enqueue(tracks, None, cx);
            }
            Action::SelectAll | Action::Invert => {
                let keys = self
                    .visible
                    .iter()
                    .filter_map(|&i| self.tracks[i].id.track());
                if action == Action::SelectAll {
                    self.selection.toggle_all(keys);
                } else {
                    self.selection.invert(keys);
                }
            }
            Action::EnqueueNext => self.enqueue_selected_next(cx),
            Action::AddToPlaylist => {
                let ids = self
                    .selected_ids()
                    .into_iter()
                    .map(TrackRef::Online)
                    .collect();
                self.picker
                    .update(cx, |picker, cx| picker.open(ids, self.user, window, cx));
            }
            Action::Delete => {
                self.confirm = self
                    .visible
                    .iter()
                    .filter_map(|i| Some((self.tracks[*i].id.track()?, &self.tracks[*i].name)))
                    .filter(|(id, _)| self.selection.contains(*id))
                    .map(|(id, name)| (id, name.clone()))
                    .collect();
                if !self.confirm.is_empty() {
                    self.restore_focus = window.focused(cx);
                    window.focus(&self.confirm_focus, cx);
                }
            }
            Action::RemoveLibrary | Action::RemovePlaylist | Action::EditTags => {}
            Action::Exit => self.selection.exit(),
        }
        cx.notify();
    }
    fn enqueue_selected_next(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() || self.prepare.is_some() {
            return;
        }
        let client = self.client.clone();
        let generation = client.begin_online_preparation();
        let epoch = self.selection.epoch;
        let user = self.user;
        let identity = (user, self.account_revision);
        let ids: HashSet<_> = ids.into_iter().collect();
        let tracks = self
            .visible
            .iter()
            .map(|&i| &self.tracks[i])
            .filter(|track| track.id.track().is_some_and(|id| ids.contains(&id)))
            .map(|track| track.queue_track())
            .collect();
        let work = cx.background_executor().spawn(async move {
            crate::online_playback::queue(
                &client,
                tracks,
                generation,
                Some(identity),
                crate::online_playback::QueueAction::BatchNext,
            )
            .await
        });
        self.prepare = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.prepare = None;
                if this.user == user {
                    match result {
                        Ok(Some(())) => {
                            if this.selection.epoch == epoch {
                                this.selection.exit();
                            }
                        }
                        Ok(None) => {}
                        Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                    }
                }
                cx.notify();
            });
        }));
    }
    pub(super) fn deletion_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> crate::confirmation::Confirmation {
        let message = if self.confirm.len() == 1 {
            crate::tf!(
                "cloud.delete_from_the_cloud_this_cannot_be_undone",
                a0 = self.confirm[0].1
            )
        } else {
            crate::tf!(
                "cloud.delete_selected_tracks_from_the_cloud_this_cannot_be_undone",
                a0 = self.confirm.len()
            )
        };
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "cloud-delete",
            !self.confirm.is_empty(),
            crate::tr!("cloud.remove_from_cloud"),
            message,
            self.confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if confirmed && this.mutation.is_none() {
                        this.delete(this.confirm.clone(), window, cx);
                    } else if !confirmed {
                        this.confirm.clear();
                        if let Some(focus) = this.restore_focus.take() {
                            window.focus(&focus, cx);
                        }
                    }
                    cx.notify();
                });
            },
        )
        .busy(self.mutation.is_some())
    }
    fn delete(
        &mut self,
        targets: Vec<(sumi_app::TrackId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = self.user else {
            return;
        };
        if targets.is_empty() {
            return;
        }
        // A response from a read started before this mutation cannot restore deleted rows.
        self.lane.invalidate();
        self.loading = false;
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            data::delete(
                &app,
                user,
                &targets.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            )
            .await
        });
        let window = window.window_handle();
        self.mutation = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.mutation = None;
                    if this.user == Some(user) {
                        match result {
                            Ok(()) => {
                                this.confirm.clear();
                                if let Some(focus) = this.restore_focus.take() {
                                    window.focus(&focus, cx);
                                }
                                this.refresh(cx);
                            }
                            Err(error) => {
                                crate::feedback::show(crate::i18n::error(&error), true, cx)
                            }
                        }
                    } else if this.active {
                        this.load_more(cx);
                    }
                    this.refresh_providers(cx);
                    cx.notify();
                })
            });
        }));
    }
}
