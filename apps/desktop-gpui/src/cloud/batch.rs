use super::*;
use crate::{
    batch_toolbar::{BatchToolbar, ToolbarCommand},
    selection::TrackRef,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloudBatchAction {
    EnqueueNext,
    AddToPlaylist,
    Delete,
    Download,
}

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
    pub(super) fn selected(&self, track: &CatalogTrack) -> bool {
        self.selection.contains(track.id)
    }
    fn selected_ids(&self) -> Vec<sumi_application::TrackId> {
        self.visible
            .iter()
            .map(|i| self.tracks[*i].id)
            .filter(|id| self.selection.contains(*id))
            .collect()
    }
    pub(super) fn toggle_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.selection
            .toggle_visible(self.tracks[self.visible[row]].id);
        cx.notify();
    }
    pub(super) fn batch_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut actions = crate::batch_toolbar::cloud_actions(
            CloudBatchAction::EnqueueNext,
            CloudBatchAction::AddToPlaylist,
            CloudBatchAction::Delete,
        )
        .to_vec();
        if crate::downloads::enabled(cx) {
            actions.push(crate::batch_toolbar::download(CloudBatchAction::Download));
        }
        BatchToolbar {
            count: self.selection.len(),
            all: self.selection.all_visible(self.visible.len()),
            busy: self.mutation.is_some() || self.prepare.is_some(),
            actions: &actions,
        }
        .render(window, cx, Self::batch_action)
    }
    fn batch_action(
        &mut self,
        command: ToolbarCommand<CloudBatchAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            ToolbarCommand::Selection(command) => {
                let keys = self.visible.iter().map(|&i| self.tracks[i].id);
                self.selection.apply_visible_command(command, keys);
            }
            ToolbarCommand::Action(CloudBatchAction::Download) => {
                let tracks = self
                    .visible
                    .iter()
                    .map(|&i| &self.tracks[i])
                    .filter(|entry| self.selected(entry))
                    .map(crate::downloads::track)
                    .collect();
                crate::downloads::enqueue(tracks, None, cx);
            }
            ToolbarCommand::Action(CloudBatchAction::EnqueueNext) => self.enqueue_selected_next(cx),
            ToolbarCommand::Action(CloudBatchAction::AddToPlaylist) => {
                let ids = self
                    .selected_ids()
                    .into_iter()
                    .map(TrackRef::Online)
                    .collect();
                self.row_actions.update(cx, |actions, cx| {
                    actions.add_to_playlist(ids, self.user, window, cx)
                });
            }
            ToolbarCommand::Action(CloudBatchAction::Delete) => {
                let targets = self
                    .visible
                    .iter()
                    .map(|i| (self.tracks[*i].id, &self.tracks[*i].title))
                    .filter(|(id, _)| self.selection.contains(*id))
                    .map(|(id, name)| (id, name.clone()))
                    .collect();
                self.deletion.open(targets, window, cx);
            }
        }
        cx.notify();
    }
    fn enqueue_selected_next(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() || self.prepare.is_some() {
            return;
        }
        let client = self.client.clone();
        let epoch = self.selection.epoch;
        let user = self.user;
        let identity = (user, self.account_revision);
        let ids: HashSet<_> = ids.into_iter().collect();
        let tracks = self
            .visible
            .iter()
            .map(|&i| &self.tracks[i])
            .filter(|track| ids.contains(&track.id))
            .cloned()
            .collect();
        self.prepare = crate::online_playback::queue_task(
            client,
            tracks,
            Some(identity),
            crate::online_playback::QueueAction::BatchNext,
            cx,
            move |this, result, cx| {
                this.prepare = None;
                if (this.user, this.account_revision) == identity {
                    match result {
                        Ok(Some(())) => {
                            this.selection.complete(epoch);
                        }
                        Ok(None) => {}
                        Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                    }
                }
                cx.notify();
            },
        );
    }
    pub(super) fn deletion_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> crate::confirmation::Confirmation {
        let message = if self.deletion.targets.len() == 1 {
            crate::tf!(
                "cloud.delete_from_the_cloud_this_cannot_be_undone",
                a0 = self.deletion.targets[0].1
            )
        } else {
            crate::tf!(
                "cloud.delete_selected_tracks_from_the_cloud_this_cannot_be_undone",
                a0 = self.deletion.targets.len()
            )
        };
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "cloud-delete",
            !self.deletion.targets.is_empty(),
            crate::tr!("cloud.remove_from_cloud"),
            message,
            self.deletion.focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if confirmed && this.mutation.is_none() {
                        this.delete(this.deletion.targets.clone(), window, cx);
                    } else if !confirmed {
                        this.deletion.cancel(window, cx);
                    }
                    cx.notify();
                });
            },
        )
        .busy(self.mutation.is_some())
    }
    fn delete(
        &mut self,
        targets: Vec<(sumi_application::TrackId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(identity) = self.account_identity() else {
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
                identity.0,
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
                    if account_matches(this.account_identity(), identity) {
                        match result {
                            Ok(()) => {
                                this.deletion.complete(window, cx);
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
