use super::*;
use crate::assets::Icon;
use crate::{
    batch_toolbar::{BatchToolbar, ToolbarCommand},
    selection::TrackRef,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnlineBatchAction {
    EnqueueNext,
    AddToPlaylist,
    Download,
    RemovePlaylist,
}

impl OnlineView {
    fn play_track(
        &mut self,
        row: usize,
        scope: crate::preferences::PlayScope,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = self.detail.as_ref() else {
            return;
        };
        if self.prepare.is_some() || row >= self.visible.len() {
            return;
        }
        let tracks = scope.select(row, self.visible.len(), |row| {
            detail.tracks[self.visible[row]].clone()
        });
        let identity = detail
            .ncm
            .as_ref()
            .and_then(|ncm| ncm.account)
            .map(|account| (Some(account.user_id), account.revision));
        self.prepare = crate::online_playback::queue_task(
            self.client.clone(),
            tracks,
            identity,
            scope.action(row),
            cx,
            move |this, result, cx| {
                this.prepare = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.notify();
            },
        );
    }

    pub(super) fn owned_playlist(&self) -> Option<(u64, data::NcmAccountIdentity)> {
        let route = self
            .route
            .as_ref()?
            .ncm_route()
            .filter(|r| r.kind == CollectionKind::Playlist)?;
        let detail = self.detail.as_ref()?;
        let ncm = detail.ncm.as_ref()?;
        let account = ncm.account?;
        (!ncm.favorite && ncm.creator_id == Some(account.user_id)).then_some((route.id, account))
    }
    pub(super) fn summarize_selection(&mut self) {
        let count = self.detail.as_ref().map_or(0, |detail| {
            self.visible
                .iter()
                .filter(|&&i| self.selection.contains(detail.tracks[i].id))
                .count()
        });
        self.selection.summarize(count);
    }
    pub(super) fn batch_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut actions = crate::batch_toolbar::track_actions(
            OnlineBatchAction::EnqueueNext,
            OnlineBatchAction::AddToPlaylist,
        )
        .to_vec();
        if crate::downloads::enabled(cx) {
            actions.push(crate::batch_toolbar::download(OnlineBatchAction::Download));
        }
        if self.owned_playlist().is_some() {
            actions.push(crate::batch_toolbar::remove_from_playlist(
                OnlineBatchAction::RemovePlaylist,
            ));
        }
        BatchToolbar {
            count: self.selection.len(),
            all: self.selection.all_visible(self.visible.len()),
            busy: self.prepare.is_some() || self.editor.read(cx).busy(),
            actions: &actions,
        }
        .render(window, cx, Self::batch_action)
    }
    fn batch_action(
        &mut self,
        command: ToolbarCommand<OnlineBatchAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = &self.detail else {
            return;
        };
        let keys = self.visible.iter().map(|&i| detail.tracks[i].id);
        match command {
            ToolbarCommand::Selection(command) => {
                self.selection.apply_visible_command(command, keys)
            }
            ToolbarCommand::Action(OnlineBatchAction::Download) => {
                let tracks: Vec<_> = self
                    .visible
                    .iter()
                    .filter_map(|&i| {
                        let entry = &detail.tracks[i];
                        if !self.selection.contains(entry.id) {
                            return None;
                        }
                        Some(crate::downloads::track(entry))
                    })
                    .collect();
                crate::downloads::enqueue(tracks, None, cx);
            }
            ToolbarCommand::Action(OnlineBatchAction::AddToPlaylist) => {
                let ids = keys
                    .filter(|&id| self.selection.contains(id))
                    .map(TrackRef::Online)
                    .collect();
                let user = detail
                    .ncm
                    .as_ref()
                    .and_then(|ncm| ncm.account)
                    .map(|account| account.user_id);
                self.row_actions.update(cx, |actions, cx| {
                    actions.add_to_playlist(ids, user, window, cx)
                });
            }
            ToolbarCommand::Action(OnlineBatchAction::EnqueueNext) => {
                if self.prepare.is_some() {
                    return;
                }
                let tracks: Vec<_> = self
                    .visible
                    .iter()
                    .filter_map(|&i| {
                        let t = &detail.tracks[i];
                        self.selection.contains(t.id).then(|| t.clone())
                    })
                    .collect();
                let client = self.client.clone();
                let identity = detail.ncm.as_ref().and_then(|ncm| {
                    ncm.account
                        .map(|account| (Some(account.user_id), account.revision))
                });
                let epoch = self.selection.epoch;
                if tracks.is_empty() {
                    return;
                }
                self.prepare = crate::online_playback::queue_task(
                    client,
                    tracks,
                    identity,
                    crate::online_playback::QueueAction::BatchNext,
                    cx,
                    move |this, result, cx| {
                        this.prepare = None;
                        match result {
                            Ok(Some(())) => this.selection.complete(epoch),
                            Err(error) => {
                                crate::feedback::show(crate::i18n::error(&error), true, cx)
                            }
                            _ => {}
                        }
                        cx.notify();
                    },
                );
            }
            ToolbarCommand::Action(OnlineBatchAction::RemovePlaylist) => {
                let ids = keys.filter(|&id| self.selection.contains(id)).collect();
                self.open_playlist_editor(editor::Intent::Remove(ids), window, cx);
            }
        }
        cx.notify();
    }
    pub(super) fn editor_finished(&mut self, event: &editor::Finished, cx: &mut Context<Self>) {
        // Even a stale completion releases the editor's busy state.
        cx.notify();
        match &event.result {
            Ok(()) => {
                let current = self.collection_generation == event.target.generation
                    && self
                        .route
                        .as_ref()
                        .and_then(|route| route.ncm_route())
                        .is_some_and(|route| {
                            route.id == event.target.id && route.kind == CollectionKind::Playlist
                        });
                if !current {
                    return;
                }
                if self.selection.epoch == event.target.selection_epoch {
                    self.selection.exit();
                }
                if event.deleted {
                    self.route = None;
                    self.detail = None;
                    self.requests.invalidate();
                    self.loading = false;
                    self.visible = Arc::default();
                    if self.active {
                        cx.emit(Navigate(Route::Home));
                    }
                } else if self.active {
                    self.reload(cx);
                } else {
                    self.detail = None;
                }
            }
            Err(error) => {
                crate::feedback::show(error.clone(), true, cx);
                if self.active
                    && self.detail.as_ref().is_some_and(|detail| {
                        detail.ncm.as_ref().and_then(|ncm| ncm.account).is_none()
                    })
                {
                    self.reload(cx);
                }
            }
        }
    }

    pub(super) fn open_playlist_editor(
        &mut self,
        intent: editor::Intent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, account)) = self.owned_playlist() else {
            return;
        };
        let Some(detail) = &self.detail else {
            return;
        };
        let title = detail.collection.title.clone();
        let target = editor::Target {
            id,
            account,
            generation: self.collection_generation,
            selection_epoch: self.selection.epoch,
        };
        self.editor.update(cx, |editor, cx| {
            editor.open(target, intent, title, window, cx)
        });
    }
    pub(super) fn track_row(
        &self,
        row: usize,
        album: bool,
        current_song: Option<sumi_application::TrackId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::menu::{ContextMenuExt, MenuItem};
        let entry = &self.detail.as_ref().expect("loaded collection").tracks[self.visible[row]];
        let id = entry.id;
        let view = cx.entity().downgrade();
        let client = self.client.clone();
        let actions = self.row_actions.downgrade();
        let activate = cx.listener(move |this, _, _, cx| {
            if this.selection.active {
                this.selection.toggle_visible(id);
                cx.notify();
            } else if let Some(scope) = this.client.row_play_scope(current_song == Some(id), cx) {
                this.play_track(row, scope, cx);
            }
        });
        let row_element = crate::online_track::presentation(
            entry,
            self.album_layout.numbers.get(row).map_or(row, |n| n - 1),
            current_song,
            &self.client,
            crate::online_track::PresentationOptions {
                show_album: album,
                metadata_links: !self.selection.active,
            },
            window,
            cx,
        )
        .render_selection(
            self.selection.active.then(|| self.selection.contains(id)),
            window,
            cx,
            activate,
        );
        crate::online_track::selection_or_double_click(
            row_element,
            cx,
            |this| this.selection.active,
            move |this, cx| {
                this.selection.toggle_visible(id);
                cx.notify();
            },
            move |this, cx| this.play_track(row, crate::preferences::PlayScope::List, cx),
        )
        .context_menu(move |menu, _, cx| {
            let target = view
                .read_with(cx, |this, _| {
                    let detail = this.detail.as_ref()?;
                    let index = *this.visible.get(row)?;
                    detail
                        .tracks
                        .get(index)
                        .filter(|entry| entry.id == id)
                        .map(crate::list_actions::Target::online)
                })
                .ok()
                .flatten();
            let Some(target) = target else {
                return menu;
            };
            let remove = view.clone();
            let owned = view
                .upgrade()
                .is_some_and(|v| v.read(cx).owned_playlist().is_some());
            let mut menu = menu;
            if owned {
                menu = menu.item(
                    MenuItem::new(crate::tr!("batch_toolbar.remove_from_playlist"))
                        .icon(Icon::ListMinus)
                        .on_click(move |_, window, cx| {
                            let _ = remove.update(cx, |this, cx| {
                                this.open_playlist_editor(
                                    editor::Intent::Remove(vec![id]),
                                    window,
                                    cx,
                                )
                            });
                        }),
                );
            }
            crate::list_actions::menu(menu, target, client.clone(), actions.clone(), cx)
        })
        .into_any_element()
    }
}
