use super::*;
use crate::{
    batch_toolbar::{Action, BatchToolbar},
    selection::{SelectionKey, TrackRef},
};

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
    fn row_key(&self, row: usize) -> Option<SelectionKey> {
        let index = self.visible[row];
        if self.online {
            self.remote[index].id.track().map(SelectionKey::Online)
        } else {
            Some(SelectionKey::Local(
                self.catalog.library.tracks[index].track_key,
            ))
        }
    }
    pub(super) fn row_selected(&self, row: usize) -> bool {
        self.row_key(row)
            .is_some_and(|id| self.selection.contains(id))
    }
    fn selected_ids(&self) -> Vec<TrackRef> {
        (0..self.visible.len())
            .filter(|&row| self.row_selected(row))
            .filter_map(|row| {
                let index = self.visible[row];
                if self.online {
                    self.remote[index].id.track().map(TrackRef::Online)
                } else {
                    Some(TrackRef::Local(
                        self.catalog.library.tracks[index].media_id.clone(),
                    ))
                }
            })
            .collect()
    }
    fn selected_local_files(&self) -> Vec<(String, String)> {
        self.visible
            .iter()
            .filter_map(|&index| {
                let track = &self.catalog.library.tracks[index];
                (self
                    .selection
                    .contains(SelectionKey::Local(track.track_key))
                    && crate::metadata_editor::supports_file(&track.source_path))
                .then(|| (track.media_id.clone(), track.label().to_owned()))
            })
            .collect()
    }
    pub(super) fn toggle_row(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.row_key(row) {
            self.selection.toggle_visible(id);
        }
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
            let work = cx
                .background_executor()
                .spawn(async move { app.queue().insert_media_batch_next(ids)?.result().await });
            self.prepare = Some(cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.prepare = None;
                    match result {
                        Ok(()) if this.selection.epoch == epoch => this.selection.exit(),
                        Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                        _ => {}
                    }
                    cx.notify();
                });
            }));
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let generation = client.begin_online_preparation();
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
                match result {
                    Ok(Some(())) if this.selection.epoch == epoch => this.selection.exit(),
                    Ok(_) => {}
                    Err(e) => crate::feedback::show(crate::i18n::error(&e), true, cx),
                }
                cx.notify();
            });
        }));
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
        self.restore_focus = window.focused(cx);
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
                            this.catalog.library.tracks.iter().filter_map(|track| {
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
            crate::batch_toolbar::TRACK_ACTIONS.to_vec()
        } else {
            crate::batch_toolbar::LOCAL_ACTIONS.to_vec()
        };
        if self.online && crate::downloads::enabled(cx) {
            actions.push(crate::batch_toolbar::DOWNLOAD);
        }
        let editable = !self.online
            && self.visible.iter().any(|&i| {
                let track = &self.catalog.library.tracks[i];
                self.selection
                    .contains(SelectionKey::Local(track.track_key))
                    && crate::metadata_editor::supports_file(&track.source_path)
            });
        actions.retain(|action| action.action != Action::EditTags || editable);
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
                if self.online {
                    let tracks = (0..self.visible.len())
                        .filter(|&row| self.row_selected(row))
                        .filter_map(|row| {
                            crate::downloads::track(&self.remote[self.visible[row]].queue_track())
                        })
                        .collect();
                    crate::downloads::enqueue(tracks, None, cx);
                }
            }
            Action::SelectAll | Action::Invert => {
                let keys = self.visible.iter().filter_map(|&index| {
                    if self.online {
                        self.remote[index].id.track().map(SelectionKey::Online)
                    } else {
                        Some(SelectionKey::Local(
                            self.catalog.library.tracks[index].track_key,
                        ))
                    }
                });
                if action == Action::SelectAll {
                    self.selection.toggle_all(keys);
                } else {
                    self.selection.invert(keys);
                }
            }
            Action::EnqueueNext => self.enqueue_selected_next(cx),
            Action::AddToPlaylist => {
                let ids = self.selected_ids();
                self.picker
                    .update(cx, |picker, cx| picker.open(ids, self.user, window, cx));
            }
            Action::Delete => self.request_delete(window, cx),
            Action::RemoveLibrary => self.remove_from_library(cx),
            Action::RemovePlaylist => {}
            Action::EditTags => {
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
            Action::Exit => self.selection.exit(),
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
                    if let Some(focus) = this.restore_focus.take() {
                        window.focus(&focus, cx);
                    }
                    if confirmed && this.mutation.is_none() {
                        this.delete_selected(targets, cx);
                    }
                    cx.notify();
                });
            },
        )
    }
}
