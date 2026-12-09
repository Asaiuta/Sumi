use super::*;
use crate::local_catalog::TrackPresentation as _;
use crate::{
    batch_toolbar::{BatchToolbar, ToolbarCommand},
    selection::{SelectionKey, TrackRef},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LikedBatchAction {
    EnqueueNext,
    AddToPlaylist,
    Download,
    RemoveLibrary,
    Delete,
    EditTags,
}

impl LikedView {
    pub(super) fn summarize_selection(&mut self) {
        let selected = if self.selection.len() == 0 {
            0
        } else {
            (0..self.visible.len())
                .filter(|&row| self.row_selected(row))
                .count()
        };
        self.selection.summarize(selected);
    }
    fn row_key(&self, row: usize) -> SelectionKey {
        let index = self.visible[row];
        if self.online {
            SelectionKey::Online(self.remote[index].id)
        } else {
            SelectionKey::Local(self.snapshot.catalog.library.tracks[index].track_key)
        }
    }
    pub(super) fn row_selected(&self, row: usize) -> bool {
        self.selection.contains(self.row_key(row))
    }
    fn selected_ids(&self) -> Vec<TrackRef> {
        (0..self.visible.len())
            .filter(|&row| self.row_selected(row))
            .map(|row| {
                let index = self.visible[row];
                if self.online {
                    TrackRef::Online(self.remote[index].id)
                } else {
                    TrackRef::Local(self.snapshot.catalog.library.tracks[index].media_id.clone())
                }
            })
            .collect()
    }
    fn selected_local_files(&self) -> Vec<(String, String)> {
        self.visible
            .iter()
            .filter_map(|&index| {
                let track = &self.snapshot.catalog.library.tracks[index];
                (self
                    .selection
                    .contains(SelectionKey::Local(track.track_key))
                    && crate::metadata_editor::supports_file(&track.source_path))
                .then(|| (track.media_id.clone(), track.label().to_owned()))
            })
            .collect()
    }
    pub(super) fn toggle_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.selection.toggle_visible(self.row_key(row));
        cx.notify();
    }
    fn enqueue_selected_next(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() || self.prepare.is_some() {
            return;
        }
        if !self.online {
            let ids = ids
                .into_iter()
                .filter_map(|id| match id {
                    TrackRef::Local(id) => Some(id),
                    _ => None,
                })
                .collect();
            let app = self.client.services.clone();
            let epoch = self.selection.epoch;
            self.prepare = Some(crate::local_actions::enqueue_next(
                app,
                ids,
                cx,
                move |this, result, cx| {
                    this.prepare = None;
                    match result {
                        Ok(()) => this.selection.complete(epoch),
                        Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                    }
                    cx.notify();
                },
            ));
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let epoch = self.selection.epoch;
        let identity = (self.user, self.account.read(cx).revision());
        let ids: std::collections::HashSet<_> = ids
            .into_iter()
            .filter_map(|id| match id {
                TrackRef::Online(id) => Some(id),
                _ => None,
            })
            .collect();
        let tracks = self
            .visible
            .iter()
            .map(|&i| &self.remote[i])
            .filter(|track| ids.contains(&track.id))
            .map(|track| track.as_ref().clone())
            .collect();
        self.prepare = crate::online_playback::queue_task(
            client,
            tracks,
            Some(identity),
            crate::online_playback::QueueAction::BatchNext,
            cx,
            move |this, result, cx| {
                this.prepare = None;
                match result {
                    Ok(Some(())) => this.selection.complete(epoch),
                    Ok(_) => {}
                    Err(e) => crate::feedback::show(crate::i18n::error(&e), true, cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }
    fn request_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.online || self.mutation.is_some() {
            return;
        }
        let selected_local_count = self
            .selected_ids()
            .iter()
            .filter(|id| matches!(id, TrackRef::Local(_)))
            .count();
        self.confirm = self.selected_local_files();
        if self.confirm.len() != selected_local_count {
            crate::feedback::show(
                crate::tm!("library.a_cue_track_cannot_be_deleted_as_a_separate_file"),
                true,
                cx,
            );
        }
        if self.confirm.is_empty() {
            return;
        }
        self.restore_focus.capture(window, cx);
        window.focus(&self.confirm_focus, cx);
        cx.notify();
    }
    fn delete_selected(&mut self, targets: Vec<(String, String)>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let epoch = self.selection.epoch;
        let work = cx.background_executor().spawn(async move {
            let result = crate::local_actions::execute(
                &client.services,
                crate::local_actions::Operation::DeleteFiles,
                targets,
            )
            .await;
            let (removed, failures) = (result.removed, result.failures);
            client.send(Command::Library);
            client.likes.refresh();
            (removed, failures)
        });
        self.mutation = Some(cx.spawn(async move |this, cx| {
            let (removed, failures) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.mutation = None;
                if failures.is_empty() && this.selection.epoch == epoch {
                    this.selection.exit();
                } else if !failures.is_empty() {
                    if this.selection.epoch == epoch {
                        let removed: std::collections::HashSet<_> = removed.into_iter().collect();
                        this.selection.retain_available(
                            this.snapshot
                                .catalog
                                .library
                                .tracks
                                .iter()
                                .filter_map(|track| {
                                    (!removed.contains(&track.media_id))
                                        .then_some(SelectionKey::Local(track.track_key))
                                }),
                        );
                        this.summarize_selection();
                    }
                    crate::feedback::show(failures.join("\n"), true, cx);
                }
                cx.notify();
            });
        }));
    }
    pub(super) fn batch_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut actions = if self.online {
            crate::batch_toolbar::track_actions(
                LikedBatchAction::EnqueueNext,
                LikedBatchAction::AddToPlaylist,
            )
            .to_vec()
        } else {
            crate::batch_toolbar::local_actions(
                LikedBatchAction::EnqueueNext,
                LikedBatchAction::AddToPlaylist,
                LikedBatchAction::RemoveLibrary,
                LikedBatchAction::Delete,
                LikedBatchAction::EditTags,
            )
            .to_vec()
        };
        if self.online && crate::downloads::enabled(cx) {
            actions.push(crate::batch_toolbar::download(LikedBatchAction::Download));
        }
        let editable = !self.online
            && self.visible.iter().any(|&i| {
                let track = &self.snapshot.catalog.library.tracks[i];
                self.selection
                    .contains(SelectionKey::Local(track.track_key))
                    && crate::metadata_editor::supports_file(&track.source_path)
            });
        actions.retain(|action| action.action != LikedBatchAction::EditTags || editable);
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
        command: ToolbarCommand<LikedBatchAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            ToolbarCommand::Selection(command) => {
                let keys = self.visible.iter().map(|&index| {
                    if self.online {
                        SelectionKey::Online(self.remote[index].id)
                    } else {
                        SelectionKey::Local(self.snapshot.catalog.library.tracks[index].track_key)
                    }
                });
                self.selection.apply_visible_command(command, keys);
            }
            ToolbarCommand::Action(LikedBatchAction::Download) => {
                if self.online {
                    let tracks = (0..self.visible.len())
                        .filter(|&row| self.row_selected(row))
                        .map(|row| crate::downloads::track(&self.remote[self.visible[row]]))
                        .collect();
                    crate::downloads::enqueue(tracks, None, cx);
                }
            }
            ToolbarCommand::Action(LikedBatchAction::EnqueueNext) => self.enqueue_selected_next(cx),
            ToolbarCommand::Action(LikedBatchAction::AddToPlaylist) => {
                let ids = self.selected_ids();
                self.row_actions.update(cx, |actions, cx| {
                    actions.add_to_playlist(ids, self.user, window, cx)
                });
            }
            ToolbarCommand::Action(LikedBatchAction::Delete) => self.request_delete(window, cx),
            ToolbarCommand::Action(LikedBatchAction::RemoveLibrary) => self.remove_from_library(cx),
            ToolbarCommand::Action(LikedBatchAction::EditTags) => {
                if !self.online {
                    let ids = self
                        .selected_local_files()
                        .into_iter()
                        .map(|(id, _)| id)
                        .collect();
                    self.row_actions
                        .update(cx, |actions, cx| actions.edit_tags(ids, window, cx));
                }
            }
        }
        cx.notify();
    }
    fn remove_from_library(&mut self, cx: &mut Context<Self>) {
        if self.online || self.mutation.is_some() {
            return;
        }
        let targets = self
            .selected_ids()
            .into_iter()
            .filter_map(|id| match id {
                TrackRef::Local(id) => Some((id, String::new())),
                _ => None,
            })
            .collect();
        let client = self.client.clone();
        let epoch = self.selection.epoch;
        let work = cx.background_executor().spawn(async move {
            let result = crate::local_actions::execute(
                &client.services,
                crate::local_actions::Operation::RemoveLibrary,
                targets,
            )
            .await;
            client.send(Command::Library);
            client.likes.refresh();
            result
        });
        self.mutation = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.mutation = None;
                if result.failures.is_empty() && this.selection.epoch == epoch {
                    this.selection.exit();
                }
                if !result.failures.is_empty() {
                    crate::feedback::show(result.failures.join("\n"), true, cx);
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
                "liked.delete_from_disk_this_cannot_be_undone",
                a0 = self.confirm[0].1
            )
        } else {
            crate::tf!(
                "library.delete_selected_tracks_from_disk_this_cannot_be_undone",
                a0 = self.confirm.len()
            )
        };
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "liked-delete",
            !self.confirm.is_empty(),
            crate::tr!("assets.delete_file"),
            message,
            self.confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    let targets = std::mem::take(&mut this.confirm);
                    this.restore_focus
                        .restore_if_owned_by(&this.confirm_focus, window, cx);
                    if confirmed && this.mutation.is_none() {
                        this.delete_selected(targets, cx);
                    }
                    cx.notify();
                });
            },
        )
    }
}
