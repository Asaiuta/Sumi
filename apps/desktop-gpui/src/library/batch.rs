use super::*;
use crate::model::TrackPresentation as _;
use crate::{
    batch_toolbar::{Action, BatchToolbar},
    client::Catalog,
    local_actions::Operation,
    selection::TrackRef,
};

pub(super) struct PendingConfirmation {
    operation: Operation,
    targets: Vec<(String, String)>,
}

impl LibraryView {
    pub(super) fn sort_changed(&mut self, cx: &mut Context<Self>) {
        self.filter_tracks(cx);
        self.scroll.reset();
        cx.notify();
    }
    pub(super) fn summarize_selection(&mut self) {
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
            crate::batch_toolbar::PLAYLIST_ACTIONS.as_slice()
        } else {
            crate::batch_toolbar::LOCAL_ACTIONS.as_slice()
        };
        let actions: Vec<_> = actions
            .iter()
            .copied()
            .filter(|action| action.action != Action::EditTags || editable)
            .collect();
        BatchToolbar {
            count: self.selection.len(),
            all: self.selection.all_visible(self.visible.len()),
            busy: self.mutation.is_some(),
            actions: &actions,
        }
        .render(window, cx, Self::batch_action)
    }
    fn batch_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::SelectAll | Action::Invert => {
                let keys = self
                    .visible
                    .iter()
                    .map(|&i| self.snapshot.catalog.library.tracks[i].track_key);
                if action == Action::SelectAll {
                    self.selection.toggle_all(keys);
                } else {
                    self.selection.invert(keys);
                }
            }
            Action::Exit => self.selection.exit(),
            Action::EditTags => {
                let ids = self.file_targets().into_iter().map(|(id, _)| id).collect();
                self.row_actions
                    .update(cx, |actions, cx| actions.edit_tags(ids, window, cx));
            }
            Action::EnqueueNext => {
                if self.mutation.is_some() {
                    return;
                }
                let ids = self.targets().into_iter().map(|(id, _)| id).collect();
                let app = self.client.services.clone();
                let epoch = self.selection.epoch;
                let work = cx
                    .background_executor()
                    .spawn(async move { app.queue().insert_media_batch_next(ids)?.result().await });
                self.mutation = Some(cx.spawn(async move |this, cx| {
                    let result = work.await;
                    let _ = this.update(cx, |this, cx| {
                        this.mutation = None;
                        match result {
                            Ok(()) if this.selection.epoch == epoch => this.selection.exit(),
                            Err(error) => {
                                crate::feedback::show(crate::i18n::error(&error), true, cx)
                            }
                            _ => {}
                        }
                        cx.notify();
                    });
                }));
            }
            Action::AddToPlaylist => {
                let ids = self
                    .targets()
                    .into_iter()
                    .map(|(id, _)| TrackRef::Local(id))
                    .collect();
                self.picker
                    .update(cx, |picker, cx| picker.open(ids, None, window, cx));
            }
            Action::Delete => {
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
            Action::Download => {}
            Action::RemoveLibrary => {
                self.mutate_local(Operation::RemoveLibrary, self.targets(), cx)
            }
            Action::RemovePlaylist => {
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
        self.restore_focus = window.focused(cx);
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
                    this.load_playlist(cx);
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
                    if let Some(focus) = this.restore_focus.take() {
                        window.focus(&focus, cx);
                    }
                    if confirmed && let Some(pending) = pending {
                        this.mutate_local(pending.operation, pending.targets, cx);
                    }
                    cx.notify();
                });
            },
        )
    }
    pub(super) fn refresh_library(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            use sumi_app::application::analysis::{library::LibraryScanMode, tasks::TaskKind};
            let mut changes = app.subscribe()?;
            let roots = app.library().roots()?.result().await?;
            let mut ids = Vec::new();
            let mut failures = Vec::new();
            for root in roots {
                match async {
                    app.analysis()
                        .rescan_library(root.root_id, LibraryScanMode::Incremental)?
                        .result()
                        .await
                }
                .await
                {
                    Ok(task) => ids.push(task.task_id),
                    Err(error) => failures.push(format!("{}: {error}", root.display_name)),
                }
            }
            while !ids.is_empty() {
                let mut pending = Vec::new();
                for id in ids {
                    let task = app
                        .analysis()
                        .task(id, TaskKind::LibraryScan)?
                        .result()
                        .await?;
                    if !task.status.is_terminal() {
                        pending.push(id);
                    } else if let Some(error) = task.error {
                        failures.push(error);
                    }
                }
                ids = pending;
                if !ids.is_empty() {
                    changes.changed().await?;
                }
            }
            Ok::<_, sumi_app::application::AppError>(failures)
        });
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh = None;
                this.client.send(Command::Library);
                match result {
                    Ok(errors) if errors.is_empty() => {
                        crate::feedback::show(crate::tm!("library.library_refreshed"), false, cx)
                    }
                    Ok(errors) => crate::feedback::show(errors.join("\n"), true, cx),
                    Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
