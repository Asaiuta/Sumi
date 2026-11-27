use super::*;
use crate::{
    batch_toolbar::{Action, BatchToolbar},
    selection::TrackRef,
};
use sumi_app::application::ncm::native_operations::PlaylistEdit;

impl OnlineView {
    fn play_track(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(entry) = self
            .detail
            .as_ref()
            .and_then(|detail| {
                self.visible
                    .get(row)
                    .and_then(|index| detail.tracks.get(*index))
            })
            .cloned()
        else {
            return;
        };
        let Some(track_id) = entry.id.track() else {
            return;
        };
        if track_id.ncm().is_some() {
            self.client.play_online(track_id);
            return;
        }
        crate::feedback::show(crate::tr!("search.provider_playback_unavailable"), true, cx);
    }

    pub(super) fn owned_playlist(&self) -> Option<(u64, (u64, u64))> {
        let route = self
            .route
            .as_ref()?
            .ncm_route()
            .filter(|r| r.kind == CollectionKind::Playlist)?;
        let detail = self.detail.as_ref()?;
        let account = detail.account?;
        (!detail.favorite && detail.creator_id == Some(account.0)).then_some((route.id, account))
    }
    pub(super) fn summarize_selection(&mut self) {
        let count = self.detail.as_ref().map_or(0, |detail| {
            self.visible
                .iter()
                .filter(|&&i| {
                    detail.tracks[i]
                        .id
                        .track()
                        .is_some_and(|id| self.selection.contains(id))
                })
                .count()
        });
        self.selection.summarize(count);
    }
    pub(super) fn batch_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut actions = crate::batch_toolbar::TRACK_ACTIONS.to_vec();
        if crate::downloads::enabled(cx) {
            actions.push(crate::batch_toolbar::DOWNLOAD);
        }
        if self.owned_playlist().is_some() {
            actions.push(crate::batch_toolbar::PLAYLIST_ACTIONS[2]);
        }
        BatchToolbar {
            count: self.selection.len(),
            all: self.selection.all_visible(self.visible.len()),
            busy: self.prepare.is_some() || self.edit_work.is_some(),
            actions: &actions,
        }
        .render(window, cx, Self::batch_action)
    }
    fn batch_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.route.as_ref().is_some_and(CollectionRoute::is_catalog)
            && !matches!(action, Action::SelectAll | Action::Invert | Action::Exit)
        {
            crate::feedback::show(crate::tr!("search.provider_playback_unavailable"), true, cx);
            return;
        }
        let Some(detail) = &self.detail else {
            return;
        };
        let keys = self
            .visible
            .iter()
            .filter_map(|&i| detail.tracks[i].id.track());
        match action {
            Action::Download => {
                let tracks: Vec<_> = self
                    .visible
                    .iter()
                    .filter_map(|&i| {
                        let entry = &detail.tracks[i];
                        entry.id.track().filter(|&id| self.selection.contains(id))?;
                        crate::downloads::track(entry)
                    })
                    .collect();
                crate::downloads::enqueue(tracks, None, cx);
            }
            Action::SelectAll => self.selection.toggle_all(keys),
            Action::Invert => self.selection.invert(keys),
            Action::Exit => self.selection.exit(),
            Action::AddToPlaylist => {
                let ids = keys
                    .filter(|&id| self.selection.contains(id))
                    .map(TrackRef::Online)
                    .collect();
                let user = detail.account.map(|a| a.0);
                self.picker
                    .update(cx, |p, cx| p.open(ids, user, window, cx));
            }
            Action::EnqueueNext => {
                if self.prepare.is_some() {
                    return;
                }
                let tracks: Vec<_> = self
                    .visible
                    .iter()
                    .filter_map(|&i| {
                        let t = &detail.tracks[i];
                        t.id.track()
                            .filter(|&id| self.selection.contains(id))
                            .map(|_| t.clone())
                    })
                    .collect();
                let client = self.client.clone();
                let identity = detail
                    .account
                    .map(|(user, revision)| (Some(user), revision));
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
                            Ok(Some(())) if this.selection.epoch == epoch => this.selection.exit(),
                            Err(error) => {
                                crate::feedback::show(crate::i18n::error(&error), true, cx)
                            }
                            _ => {}
                        }
                        cx.notify();
                    },
                );
            }
            Action::RemovePlaylist => {
                let ids = keys.filter(|&id| self.selection.contains(id)).collect();
                self.request_removal(ids, window, cx);
            }
            Action::RemoveLibrary | Action::Delete | Action::EditTags => {}
        }
        cx.notify();
    }
    pub(super) fn edit_playlist(
        &mut self,
        edit: PlaylistEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_work.is_some() {
            return;
        }
        let Some((id, account)) = self.owned_playlist() else {
            return;
        };
        let app = self.client.services.clone();
        let deleted = matches!(edit, PlaylistEdit::Delete);
        let epoch = self.selection.epoch;
        let work = cx.background_executor().spawn(async move {
            app.ncm()
                .edit_online_playlist(account, id, edit)?
                .result()
                .await
        });
        self.edit_work = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.edit_work = None;
                match result {
                    Ok(()) => {
                        if !this
                            .route
                            .as_ref()
                            .and_then(|route| route.ncm_route())
                            .is_some_and(|route| {
                                route.id == id && route.kind == CollectionKind::Playlist
                            })
                        {
                            cx.notify();
                            return;
                        }
                        this.edit_open = false;
                        if let Some(focus) = this.restore_focus.take() {
                            window.focus(&focus, cx);
                        }
                        if this.selection.epoch == epoch {
                            this.selection.exit();
                        }
                        if deleted {
                            this.route = None;
                            this.detail = None;
                            this.requests.invalidate();
                            this.loading = false;
                            this.visible.clear();
                            cx.emit(Navigate(Route::Home));
                        } else {
                            this.reload(cx);
                        }
                    }
                    Err(error) => {
                        crate::feedback::show(crate::i18n::error(&error), true, cx);
                        if this.active && this.detail.as_ref().is_some_and(|d| d.account.is_none())
                        {
                            this.reload(cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }
    fn request_removal(
        &mut self,
        ids: Vec<sumi_app::TrackId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        self.open_editor(false, window, cx);
        self.edit_remove = ids;
    }
    pub(super) fn open_editor(
        &mut self,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.owned_playlist().is_none() || self.edit_work.is_some() {
            return;
        }
        self.edit_remove.clear();
        self.edit_delete = delete;
        self.edit_open = true;
        if let Some(detail) = &self.detail {
            self.edit_name.update(cx, |input, cx| {
                input.set_value(detail.collection.title.clone(), window, cx)
            });
        }
        self.restore_focus = window.focused(cx);
        window.focus(&self.edit_focus, cx);
        cx.notify();
    }
    fn close_editor(&mut self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit_work.is_some() {
            return;
        }
        if confirmed {
            let edit = if !self.edit_remove.is_empty() {
                PlaylistEdit::RemoveTracks(self.edit_remove.clone())
            } else if self.edit_delete {
                PlaylistEdit::Delete
            } else {
                PlaylistEdit::Rename(self.edit_name.read(cx).value().to_string())
            };
            self.edit_playlist(edit, window, cx);
        } else {
            self.edit_open = false;
            if let Some(focus) = self.restore_focus.take() {
                window.focus(&focus, cx);
            }
        }
        cx.notify();
    }
    pub(super) fn editor(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::base::Dialog;
        let view = cx.entity().downgrade();
        let busy = self.edit_work.is_some();
        if self.edit_delete || !self.edit_remove.is_empty() {
            return crate::confirmation::Confirmation::new(
                "online-playlist-delete",
                self.edit_open,
                if self.edit_delete {
                    crate::tr!("library.delete_playlist")
                } else {
                    crate::tr!("batch_toolbar.remove_from_playlist")
                },
                if self.edit_delete {
                    crate::tr!("online.delete_this_playlist_this_cannot_be_undone").into()
                } else {
                    crate::tf!(
                        "library.remove_tracks_from_this_playlist",
                        a0 = self.edit_remove.len()
                    )
                },
                self.edit_focus.clone(),
                move |confirmed, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close_editor(confirmed, window, cx));
                },
            )
            .busy(busy)
            .into_any_element();
        }
        let p = crate::modal::Presentation::sample(
            "online-playlist-rename",
            self.edit_open,
            window,
            cx,
        );
        if !p.visible {
            return div().into_any_element();
        }
        let active = self.edit_open;
        let colors = crate::theme::colors(cx);
        Dialog::new(cx)
            .focus_handle(self.edit_focus.clone())
            .on_ok(move |_, _, _| active && !busy)
            .on_cancel(move |_, _, _| active && !busy)
            .request_close(move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| this.close_editor(confirmed, window, cx));
            })
            .backdrop(p.backdrop())
            .popup(
                p.frame(crate::tr!("online.rename_playlist"), 400., busy, window, cx)
                    .child(div().px(p.unit(20.)).child(crate::text_input::field(
                        "online-playlist-name",
                        crate::text_input::TextInput::new(&self.edit_name),
                        busy,
                        crate::text_input::FieldSurface {
                            scale: p.scale,
                            background: colors.surface,
                        },
                        window,
                        cx,
                    )))
                    .child(
                        p.footer().child(p.cancel(busy)).child(
                            crate::controls::ActionButton::labeled(
                                "online-name-confirm",
                                crate::tr!("close.confirm"),
                                36.,
                            )
                            .solid(colors.accent, colors.on_accent)
                            .disabled(busy || self.edit_name.read(cx).value().trim().is_empty())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(gpui_kit::base::actions::Confirm { secondary: false }),
                                    cx,
                                )
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
    pub(super) fn track_row(
        &self,
        row: usize,
        album: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::menu::{ContextMenuExt, MenuItem};
        let entry = &self.detail.as_ref().expect("loaded collection").tracks[self.visible[row]];
        let Some(id) = entry.id.track() else {
            return div().into_any_element();
        };
        let view = cx.entity().downgrade();
        let client = self.client.clone();
        let actions = self.row_actions.downgrade();
        let activate = cx.listener(move |this, _, _, cx| {
            if this.selection.active {
                this.selection.toggle_visible(id);
                cx.notify();
            } else {
                this.play_track(row, cx);
            }
        });
        let row_element = crate::online_track::presentation(
            entry,
            self.album_layout.numbers.get(row).map_or(row, |n| n - 1),
            self.current_song,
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
            move |this, cx| this.play_track(row, cx),
        )
        .context_menu(move |menu, _, cx| {
            let target = view
                .read_with(cx, |this, _| {
                    let detail = this.detail.as_ref()?;
                    let index = *this.visible.get(row)?;
                    detail
                        .tracks
                        .get(index)
                        .filter(|entry| entry.id.track() == Some(id))
                        .map(crate::list_actions::Target::online)
                })
                .ok()
                .flatten();
            let Some(target) = target else {
                return menu;
            };
            let remove = view.clone();
            let bulk = view.clone();
            let owned = view
                .upgrade()
                .is_some_and(|v| v.read(cx).owned_playlist().is_some());
            let mut menu =
                crate::list_actions::menu(menu, target, client.clone(), actions.clone(), cx).item(
                    MenuItem::new(crate::tr!("library.batch_actions")).on_click(move |_, _, cx| {
                        let _ = bulk.update(cx, |this, cx| {
                            this.selection.enter();
                            this.selection.toggle_visible(id);
                            cx.notify();
                        });
                    }),
                );
            if owned {
                menu = menu.item(
                    MenuItem::new(crate::tr!("batch_toolbar.remove_from_playlist")).on_click(
                        move |_, window, cx| {
                            let _ = remove
                                .update(cx, |this, cx| this.request_removal(vec![id], window, cx));
                        },
                    ),
                );
            }
            menu
        })
        .into_any_element()
    }
}
