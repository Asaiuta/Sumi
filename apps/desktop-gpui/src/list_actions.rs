//! Shared row menus and their single-item playlist/file action lane.
use crate::{
    client::{Client, Command},
    local_actions::Operation,
    selection::TrackRef,
};
use gpui_kit::*;
use std::sync::Arc;

#[derive(Clone)]
pub struct Target {
    pub title: String,
    pub info: Option<String>,
    pub item: Option<TrackRef>,
    pub path: Option<String>,
    pub playlist: Option<String>,
    pub online: Option<sumi_app::application::ncm::browse::Entry>,
    pub can_edit_metadata: bool,
    pub can_delete_file: bool,
}
impl Target {
    pub fn local(track: &crate::model::Track) -> Self {
        let (path, is_cue_track) = track
            .source_path
            .split_once(sumi_app::cue_sheet::VIRTUAL_SOURCE_MARKER)
            .map_or((track.source_path.as_str(), false), |(path, _)| {
                (path, true)
            });
        Self {
            title: track.label().into(),
            info: Some(crate::tf!(
                "list_actions.added_updated",
                a0 = track.label(),
                a1 = crate::local_catalog::artist(track),
                a2 = path,
                a3 = date(track.added_at),
                a4 = date(track.updated_at)
            )),
            item: Some(TrackRef::Local(track.media_id.clone())),
            path: std::path::Path::new(path)
                .is_absolute()
                .then(|| path.to_string()),
            playlist: None,
            online: None,
            can_edit_metadata: crate::metadata_editor::supports_file(&track.source_path),
            can_delete_file: !is_cue_track,
        }
    }
    pub fn online(track: &crate::ncm::Entry) -> Self {
        Self {
            title: track.name.clone(),
            info: None,
            item: track.id.track().map(TrackRef::Online),
            path: None,
            playlist: None,
            online: Some(track.queue_track()),
            can_edit_metadata: false,
            can_delete_file: false,
        }
    }
}

pub struct ListActions {
    client: Arc<Client>,
    picker: Entity<crate::playlist_picker::PlaylistPicker>,
    editor: Option<Entity<crate::metadata_editor::MetadataEditor>>,
    pending: Option<Target>,
    pending_operation: Option<Operation>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    work: Option<Task<()>>,
}
impl ListActions {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            editor: None,
            picker: cx
                .new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx)),
            client,
            pending: None,
            pending_operation: None,
            focus: cx.focus_handle(),
            restore: None,
            work: None,
        }
    }
    fn action(
        &mut self,
        action: crate::player::track_menu::Action,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::player::track_menu::Action;
        match action {
            Action::AddToPlaylist => {
                if let Some(item) = target.item {
                    let user = self.client.online_likes.snapshot().user;
                    self.picker
                        .update(cx, |p, cx| p.open(vec![item], user, window, cx));
                }
            }
            Action::OpenLocation => {
                if let Some(path) = target.path
                    && let Err(error) = crate::player::track_menu::open_location(&path)
                {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
            }
            Action::CopyFile => {
                if let Some(path) = target.path
                    && let Err(error) = crate::player::track_menu::copy_file_to_clipboard(
                        std::path::Path::new(&path),
                    )
                {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
            }
            Action::CopyPath => {
                if let Some(path) = target.path {
                    cx.write_to_clipboard(ClipboardItem::new_string(path));
                }
            }
            Action::CopyTitle => cx.write_to_clipboard(ClipboardItem::new_string(
                target.info.unwrap_or(target.title),
            )),
            Action::CopyId => {
                if let Some(TrackRef::Online(id)) = target.item {
                    cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()));
                }
            }
            Action::Share => {
                if let Some(TrackRef::Online(sumi_app::TrackId::Ncm(id))) = target.item {
                    cx.write_to_clipboard(ClipboardItem::new_string(format!(
                        "https://music.163.com/song?id={id}"
                    )));
                }
            }
            Action::DeleteFile => {
                if self.work.is_none() && target.can_delete_file {
                    self.pending = Some(target);
                    self.pending_operation = Some(Operation::DeleteFiles);
                    self.restore = window.focused(cx);
                    window.focus(&self.focus, cx);
                }
            }
            Action::Comments | Action::SearchSame => {}
        }
        cx.notify();
    }
    pub fn edit_tags(&mut self, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.get_or_insert_with(|| {
            cx.new(|cx| {
                crate::metadata_editor::MetadataEditor::new(self.client.clone(), window, cx)
            })
        });
        editor.update(cx, |editor, cx| editor.open(ids, window, cx));
        cx.notify();
    }
    fn enqueue(
        &mut self,
        entry: sumi_app::application::ncm::browse::Entry,
        cx: &mut Context<Self>,
    ) {
        if self.work.is_some() {
            return;
        }
        let client = self.client.clone();
        let generation = client.begin_online_preparation();
        let work = cx.background_executor().spawn(async move {
            crate::online_playback::queue(
                &client,
                vec![entry],
                generation,
                None,
                crate::online_playback::QueueAction::Next,
            )
            .await
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.notify();
            });
        }));
    }
    fn enqueue_path(&mut self, path: String, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            app.queue()
                .insert(
                    vec![sumi_app::application::queue::QueueSource {
                        path,
                        source_key: None,
                    }],
                    sumi_app::app_database::QueuePlacement::Next,
                )?
                .result()
                .await
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.notify();
            });
        }));
    }
    fn remove(&mut self, operation: Operation, target: Target, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let Some(TrackRef::Local(id)) = target.item else {
            return;
        };
        let client = self.client.clone();
        let work = cx.background_executor().spawn(async move {
            let result = crate::local_actions::execute(
                &client.services,
                operation,
                vec![(id, target.title)],
            )
            .await;
            client.send(Command::Library);
            client.likes.refresh();
            result
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                if !result.failures.is_empty() {
                    crate::feedback::show(result.failures.join("\n"), true, cx);
                }
                cx.notify();
            });
        }));
    }
}
impl Render for ListActions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        div()
            .absolute()
            .child(self.picker.clone())
            .children(self.editor.clone())
            .child(crate::confirmation::Confirmation::new(
                "list-delete-file",
                self.pending.is_some(),
                if matches!(self.pending_operation, Some(Operation::RemovePlaylist(_))) {
                    crate::tr!("batch_toolbar.remove_from_playlist")
                } else {
                    crate::tr!("assets.delete_file")
                },
                self.pending.as_ref().map_or(String::new(), |t| {
                    if matches!(self.pending_operation, Some(Operation::RemovePlaylist(_))) {
                        crate::tf!("list_actions.remove_from_this_playlist", a0 = t.title)
                    } else {
                        crate::tf!("liked.delete_from_disk_this_cannot_be_undone", a0 = t.title)
                    }
                }),
                self.focus.clone(),
                move |confirmed, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let target = this.pending.take();
                        if let Some(focus) = this.restore.take() {
                            window.focus(&focus, cx);
                        }
                        let operation = this.pending_operation.take();
                        if confirmed && let (Some(target), Some(operation)) = (target, operation) {
                            this.remove(operation, target, cx);
                        }
                        cx.notify();
                    });
                },
            ))
    }
}

pub fn menu(
    mut menu: crate::menu::Menu,
    target: Target,
    client: Arc<Client>,
    actions: WeakEntity<ListActions>,
    cx: &App,
) -> crate::menu::Menu {
    use crate::menu::MenuItem;
    if target.can_edit_metadata
        && target.path.is_some()
        && let Some(TrackRef::Local(id)) = target.item.clone()
    {
        let editor = actions.clone();
        menu = menu.item(
            MenuItem::new(crate::tr!("batch_toolbar.edit_metadata")).on_click(
                move |_, window, cx| {
                    let _ = editor.update(cx, |actions, cx| {
                        actions.edit_tags(vec![id.clone()], window, cx)
                    });
                },
            ),
        );
    }
    if let Some(entry) = &target.online {
        menu = crate::downloads::menu(menu, entry, cx);
    }
    if target.item.is_none()
        && let Some(path) = target.path.clone()
    {
        let play = client.clone();
        let next = actions.clone();
        let next_path = path.clone();
        menu = menu
            .item(
                MenuItem::new(crate::tr!("assets.play")).on_click(move |_, _, _| {
                    play.send(Command::Load {
                        path: path.clone(),
                        source_key: None,
                    })
                }),
            )
            .item(
                MenuItem::new(crate::tr!("daily.play_next")).on_click(move |_, _, cx| {
                    let path = next_path.clone();
                    let _ = next.update(cx, |a, cx| a.enqueue_path(path, cx));
                }),
            );
    }
    if let Some(item) = target.item.clone() {
        let play = client.clone();
        let next = client.clone();
        let next_item = item.clone();
        let target_online = target.online.clone();
        let next_actions = actions.clone();
        menu = menu
            .item(
                MenuItem::new(crate::tr!("assets.play")).on_click(move |_, _, _| match &item {
                    TrackRef::Local(id) => play.send(Command::PlayLibrary {
                        ids: vec![id.clone()],
                        start: id.clone(),
                    }),
                    TrackRef::Online(id) => play.send(Command::PlayOnline(*id)),
                }),
            )
            .item(
                MenuItem::new(crate::tr!("daily.play_next")).on_click(move |_, _, cx| {
                    match &next_item {
                        TrackRef::Local(id) => {
                            next.send(Command::EnqueueNextMedia(vec![id.clone()]))
                        }
                        TrackRef::Online(_) => {
                            if let Some(entry) = target_online.clone() {
                                let _ = next_actions
                                    .update(cx, |actions, cx| actions.enqueue(entry, cx));
                            }
                        }
                    }
                }),
            );
    }
    let mut context = crate::player::track_menu::Context {
        title: target.title.clone(),
        track_id: match target.item {
            Some(TrackRef::Online(id)) => Some(id),
            _ => None,
        },
        can_add: target.item.is_some(),
        player_actions: false,
        local_actions: target.path.is_some(),
        local_path: target.path.clone(),
        media_id: match &target.item {
            Some(TrackRef::Local(id)) if target.can_delete_file => Some(id.clone()),
            _ => None,
        },
        copy_label: if target.info.is_some() {
            crate::tr!("list_actions.copy_track_information")
        } else {
            crate::tr!("list_actions.copy_title")
        },
    };
    // The shared builder supplies add/path/copy items; collection mutations sit
    // after file actions and before the trailing information submenu.
    let tail = context.clone();
    context.title.clear();
    context.track_id = None;
    context.media_id = None;
    let first_actions = actions.clone();
    let first_target = target.clone();
    menu =
        crate::player::track_menu::build(menu.separator(), context, move |action, window, cx| {
            let _ = first_actions.update(cx, |a, cx| {
                a.action(action, first_target.clone(), window, cx)
            });
        });
    if matches!(target.item, Some(TrackRef::Local(_))) {
        let action = actions.clone();
        let t = target.clone();
        menu = menu.item(
            MenuItem::new(crate::tr!("batch_toolbar.remove_from_library")).on_click(
                move |_, _, cx| {
                    let _ = action.update(cx, |a, cx| {
                        a.remove(Operation::RemoveLibrary, t.clone(), cx)
                    });
                },
            ),
        );
        if let Some(id) = target.playlist.clone() {
            let action = actions.clone();
            let t = target.clone();
            menu = menu.item(
                MenuItem::new(crate::tr!("batch_toolbar.remove_from_playlist")).on_click(
                    move |_, window, cx| {
                        let _ = action.update(cx, |a, cx| {
                            if a.work.is_none() {
                                a.pending = Some(t.clone());
                                a.pending_operation = Some(Operation::RemovePlaylist(id.clone()));
                                a.restore = window.focused(cx);
                                window.focus(&a.focus, cx);
                                cx.notify();
                            }
                        });
                    },
                ),
            );
        }
    }
    if target.can_delete_file
        && target.path.is_some()
        && matches!(target.item, Some(TrackRef::Local(_)))
    {
        let action = actions.clone();
        let t = target.clone();
        menu = menu.item(MenuItem::new(crate::tr!("assets.delete_file")).on_click(
            move |_, window, cx| {
                let _ = action.update(cx, |a, cx| {
                    a.action(
                        crate::player::track_menu::Action::DeleteFile,
                        t.clone(),
                        window,
                        cx,
                    )
                });
            },
        ));
    }
    let context = crate::player::track_menu::Context {
        can_add: false,
        local_actions: false,
        ..tail
    };
    crate::player::track_menu::build(menu.separator(), context, move |action, window, cx| {
        let _ = actions.update(cx, |a, cx| a.action(action, target.clone(), window, cx));
    })
}

fn date(epoch: Option<u64>) -> String {
    epoch
        .and_then(|n| i64::try_from(n).ok())
        .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y/%m/%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| crate::tr!("list_actions.unknown").into())
}
