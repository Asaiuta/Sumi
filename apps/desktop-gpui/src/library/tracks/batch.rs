use super::*;
use crate::local_catalog::TrackPresentation as _;
use crate::{
    batch_toolbar::{BatchToolbar, ToolbarCommand},
    local_actions::Operation,
    selection::TrackRef,
    service_adapter::Catalog,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TracksBatchAction {
    EnqueueNext,
    AddToPlaylist,
    EditTags,
    Delete,
    RemoveLibrary,
    RemovePlaylist,
}

pub(super) struct PendingConfirmation {
    operation: Operation,
    targets: Vec<(String, String)>,
}

impl Tracks {
    pub(super) fn sort_changed(&mut self, cx: &mut Context<Self>) {
        self.filter_tracks(cx);
        self.scroll.reset();
        cx.notify();
    }
    pub(super) fn summarize_selection(&mut self) {
        if self.selection.len() == 0 {
            return;
        }
        self.selection.summarize(
            self.visible
                .iter()
                .filter(|&&i| {
                    self.selection
                        .contains(self.snapshot.catalog.library.tracks[i].track_key)
                })
                .count(),
        );
    }
    pub(super) fn retain_selection(&mut self, next: &Catalog) {
        if Arc::ptr_eq(&self.snapshot.catalog.library, &next.library) {
            return;
        }
        self.selection
            .retain_available(next.library.tracks.iter().filter_map(|track| {
                self.snapshot
                    .catalog
                    .collections
                    .media_indices
                    .get(&track.media_id)
                    .filter(|&&i| {
                        self.snapshot.catalog.library.tracks[i].track_key == track.track_key
                    })
                    .map(|_| track.track_key)
            }));
    }
    fn targets(&self) -> Vec<(String, String)> {
        self.visible
            .iter()
            .filter_map(|&i| {
                let track = &self.snapshot.catalog.library.tracks[i];
                self.selection
                    .contains(track.track_key)
                    .then(|| (track.media_id.clone(), track.label().into()))
            })
            .collect()
    }
    fn file_targets(&self) -> Vec<(String, String)> {
        self.visible
            .iter()
            .filter_map(|&i| {
                let track = &self.snapshot.catalog.library.tracks[i];
                (self.selection.contains(track.track_key)
                    && crate::metadata_editor::supports_file(&track.source_path))
                .then(|| (track.media_id.clone(), track.label().into()))
            })
            .collect()
    }
    pub(super) fn batch_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let editable = self.visible.iter().any(|&i| {
            let track = &self.snapshot.catalog.library.tracks[i];
            self.selection.contains(track.track_key)
                && crate::metadata_editor::supports_file(&track.source_path)
        });
        let actions = if matches!(self.route, Route::Playlist(_)) {
            crate::batch_toolbar::playlist_actions(
                TracksBatchAction::EnqueueNext,
                TracksBatchAction::AddToPlaylist,
                TracksBatchAction::RemovePlaylist,
                TracksBatchAction::RemoveLibrary,
                TracksBatchAction::Delete,
                TracksBatchAction::EditTags,
            )
            .to_vec()
        } else {
            crate::batch_toolbar::local_actions(
                TracksBatchAction::EnqueueNext,
                TracksBatchAction::AddToPlaylist,
                TracksBatchAction::RemoveLibrary,
                TracksBatchAction::Delete,
                TracksBatchAction::EditTags,
            )
            .to_vec()
        };
        let actions: Vec<_> = actions
            .iter()
            .copied()
            .filter(|action| action.action != TracksBatchAction::EditTags || editable)
            .collect();
        BatchToolbar {
            count: self.selection.len(),
            all: self.selection.all_visible(self.visible.len()),
            busy: self.mutation.is_some(),
            actions: &actions,
        }
        .render(window, cx, Self::batch_action)
    }
    fn batch_action(
        &mut self,
        command: ToolbarCommand<TracksBatchAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            ToolbarCommand::Selection(command) => {
                let keys = self
                    .visible
                    .iter()
                    .map(|&i| self.snapshot.catalog.library.tracks[i].track_key);
                self.selection.apply_visible_command(command, keys);
            }
            ToolbarCommand::Action(TracksBatchAction::EditTags) => {
                let ids = self.file_targets().into_iter().map(|(id, _)| id).collect();
                self.row_actions
                    .update(cx, |actions, cx| actions.edit_tags(ids, window, cx));
            }
            ToolbarCommand::Action(TracksBatchAction::EnqueueNext) => {
                if self.mutation.is_some() {
                    return;
                }
                let ids = self.targets().into_iter().map(|(id, _)| id).collect();
                let app = self.client.services.clone();
                let epoch = self.selection.epoch;
                self.mutation = Some(crate::local_actions::enqueue_next(
                    app,
                    ids,
                    cx,
                    move |this, result, cx| {
                        this.mutation = None;
                        match result {
                            Ok(()) => this.selection.complete(epoch),
                            Err(error) => {
                                crate::feedback::show(crate::i18n::error(&error), true, cx)
                            }
                        }
                        cx.notify();
                    },
                ));
            }
            ToolbarCommand::Action(TracksBatchAction::AddToPlaylist) => {
                let ids = self
                    .targets()
                    .into_iter()
                    .map(|(id, _)| TrackRef::Local(id))
                    .collect();
                self.row_actions.update(cx, |actions, cx| {
                    actions.add_to_playlist(ids, None, window, cx)
                });
            }
            ToolbarCommand::Action(TracksBatchAction::Delete) => {
                let all = self.targets();
                let files = self.file_targets();
                if files.len() != all.len() {
                    crate::feedback::show(
                        crate::tm!("library.a_cue_track_cannot_be_deleted_as_a_separate_file"),
                        true,
                        cx,
                    );
                }
                self.request_delete(files, window, cx);
            }
            ToolbarCommand::Action(TracksBatchAction::RemoveLibrary) => {
                self.mutate_local(Operation::RemoveLibrary, self.targets(), cx)
            }
            ToolbarCommand::Action(TracksBatchAction::RemovePlaylist) => {
                if let Route::Playlist(id) = &self.route {
                    let operation = Operation::RemovePlaylist(id.clone());
                    self.request_confirmation(operation, self.targets(), window, cx);
                }
            }
        }
        cx.notify();
    }
    pub(super) fn request_delete(
        &mut self,
        targets: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_confirmation(Operation::DeleteFiles, targets, window, cx);
    }

    fn request_confirmation(
        &mut self,
        operation: Operation,
        targets: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mutation.is_some() || targets.is_empty() {
            return;
        }
        self.confirm = Some(PendingConfirmation { operation, targets });
        self.restore_focus.capture(window, cx);
        window.focus(&self.confirm_focus, cx);
        cx.notify();
    }
    pub(super) fn mutate_local(
        &mut self,
        operation: Operation,
        targets: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.mutation.is_some() || targets.is_empty() {
            return;
        }
        let client = self.client.clone();
        let epoch = self.selection.epoch;
        let route = self.route.clone();
        let work = cx.background_executor().spawn(async move {
            let result = crate::local_actions::execute(&client.services, operation, targets).await;
            client.send(Command::Library);
            client.likes.refresh();
            result
        });
        self.mutation = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.mutation = None;
                if this.selection.epoch == epoch && this.route == route {
                    if result.failures.is_empty() {
                        this.selection.exit();
                    } else {
                        let removed: std::collections::HashSet<_> =
                            result.removed.into_iter().collect();
                        this.selection.retain_available(
                            this.snapshot
                                .catalog
                                .library
                                .tracks
                                .iter()
                                .filter(|t| !removed.contains(&t.media_id))
                                .map(|t| t.track_key),
                        );
                        this.summarize_selection();
                    }
                    cx.emit(Event::ReloadPlaylist);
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
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "library-delete",
            self.confirm.is_some(),
            if self
                .confirm
                .as_ref()
                .is_some_and(|pending| matches!(pending.operation, Operation::RemovePlaylist(_)))
            {
                crate::tr!("batch_toolbar.remove_from_playlist")
            } else {
                crate::tr!("assets.delete_file")
            },
            if self
                .confirm
                .as_ref()
                .is_some_and(|pending| matches!(pending.operation, Operation::RemovePlaylist(_)))
            {
                crate::tf!(
                    "library.remove_tracks_from_this_playlist",
                    a0 = self
                        .confirm
                        .as_ref()
                        .map_or(0, |pending| pending.targets.len())
                )
            } else {
                crate::tf!(
                    "library.delete_selected_tracks_from_disk_this_cannot_be_undone",
                    a0 = self
                        .confirm
                        .as_ref()
                        .map_or(0, |pending| pending.targets.len())
                )
            },
            self.confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    let pending = this.confirm.take();
                    this.restore_focus
                        .restore_if_owned_by(&this.confirm_focus, window, cx);
                    if confirmed && let Some(pending) = pending {
                        this.mutate_local(pending.operation, pending.targets, cx);
                    }
                    cx.notify();
                });
            },
        )
    }
}
