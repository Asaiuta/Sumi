//! Shared row menus and their single-item playlist/file action lane.
use crate::local_catalog::TrackPresentation as _;
use crate::{
    local_actions::Operation,
    selection::TrackRef,
    service_adapter::{Client, Command},
};
use gpui_kit::*;
use std::sync::Arc;

#[derive(Clone)]
pub struct Target {
    pub title: String,
    pub artist: String,
    pub artwork_key: Option<String>,
    pub item: Option<TrackRef>,
    pub path: Option<String>,
    pub playlist: Option<String>,
    pub online: Option<sumi_application::application::catalog::CatalogTrack>,
    pub can_edit_metadata: bool,
    pub can_delete_file: bool,
}
impl Target {
    pub fn local(track: &crate::local_catalog::Track) -> Self {
        let (path, is_cue_track) = track
            .source_path
            .split_once(sumi_application::cue_sheet::VIRTUAL_SOURCE_MARKER)
            .map_or((track.source_path.as_str(), false), |(path, _)| {
                (path, true)
            });
        Self {
            title: track.label().into(),
            artist: crate::local_catalog::artist_credit(track).into(),
            artwork_key: Some(track.media_id.clone()),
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
    pub fn online(track: &sumi_application::application::catalog::CatalogTrack) -> Self {
        Self {
            title: track.title.clone(),
            artist: track.artist_names(),
            artwork_key: track.artwork_url.clone(),
            item: Some(TrackRef::Online(track.id)),
            path: None,
            playlist: None,
            online: Some(track.clone()),
            can_edit_metadata: false,
            can_delete_file: false,
        }
    }
}

struct PendingConfirmation {
    target: Target,
    operation: Operation,
}

pub struct ListActions {
    client: Arc<Client>,
    picker: Option<Entity<crate::playlist_picker::PlaylistPicker>>,
    editor: Option<Entity<crate::metadata_editor::MetadataEditor>>,
    pending: Option<PendingConfirmation>,
    focus: FocusHandle,
    restore: crate::modal::FocusRestore,
    work: Option<Task<()>>,
    clipboard_work: Option<Task<()>>,
}
impl ListActions {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        Self {
            editor: None,
            picker: None,
            client,
            pending: None,
            focus: cx.focus_handle(),
            restore: crate::modal::FocusRestore::default(),
            work: None,
            clipboard_work: None,
        }
    }
    pub fn add_to_playlist(
        &mut self,
        ids: Vec<TrackRef>,
        user: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = self.picker.get_or_insert_with(|| {
            cx.new(|cx| {
                crate::playlist_picker::PlaylistPicker::new(self.client.clone(), window, cx)
            })
        });
        picker.update(cx, |picker, cx| picker.open(ids, user, window, cx));
        cx.notify();
    }

    fn action(
        &mut self,
        action: crate::track_menu::Action,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::track_menu::Action;
        let copy_title = &target.title;
        let track_id = target.item.as_ref().and_then(|item| match item {
            TrackRef::Online(id) => Some(*id),
            TrackRef::Local(_) => None,
        });
        match action {
            Action::AddToPlaylist => {
                if let Some(item) = target.item {
                    let user = self.client.online_likes.snapshot().user;
                    self.add_to_playlist(vec![item], user, window, cx);
                }
            }
            Action::OpenLocation => {
                if let Some(path) = target.path {
                    cx.reveal_path(std::path::Path::new(&path));
                }
            }
            Action::CopyFile => {
                if let Some(path) = target.path {
                    let work = cx.background_executor().spawn(async move {
                        let path = std::path::PathBuf::from(path);
                        if !std::fs::metadata(&path)?.is_file() {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidInput,
                                "The selected path is not a file",
                            ));
                        }
                        Ok(path)
                    });
                    self.clipboard_work = Some(cx.spawn(async move |this, cx| {
                        let checked = work.await;
                        let _ = this.update(cx, |this, cx| {
                            this.clipboard_work = None;
                            let result = checked
                                .and_then(|path| crate::track_menu::copy_file_to_clipboard(&path));
                            if let Err(error) = result {
                                crate::feedback::show(crate::i18n::error(&error), true, cx);
                            }
                        });
                    }));
                }
            }
            Action::CopyPath => {
                if let Some(path) = target.path {
                    cx.write_to_clipboard(ClipboardItem::new_string(path));
                }
            }
            Action::CopyTitle | Action::CopyId | Action::Share => {
                if let Some(value) =
                    crate::track_menu::clipboard_value(action, copy_title, track_id)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(value));
                }
            }
            Action::DeleteFile => {
                if self.work.is_none() && target.can_delete_file {
                    self.pending = Some(PendingConfirmation {
                        target,
                        operation: Operation::DeleteFiles,
                    });
                    self.restore.capture(window, cx);
                    window.focus(&self.focus, cx);
                }
            }
            Action::Comments | Action::SearchSame => {
                let action = if action == Action::Comments {
                    crate::actions::Action::SongComments {
                        title: target.title,
                        artist: target.artist,
                        track_id,
                    }
                } else {
                    crate::actions::Action::Navigate(crate::navigation::Route::Search(
                        target.title,
                        crate::ncm::Kind::Song,
                        sumi_application::application::catalog::Provider::Ncm,
                    ))
                };
                cx.defer(move |cx| crate::actions::dispatch(action, cx));
            }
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
        entry: sumi_application::application::catalog::CatalogTrack,
        cx: &mut Context<Self>,
    ) {
        if self.work.is_some() {
            return;
        }
        let client = self.client.clone();
        self.work = crate::online_playback::queue_task(
            client,
            vec![entry],
            None,
            crate::online_playback::QueueAction::Next,
            cx,
            |this, result, cx| {
                this.work = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.notify();
            },
        );
    }
    fn enqueue_path(&mut self, path: String, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            app.queue()
                .insert(
                    vec![sumi_application::application::queue::QueueSource {
                        path,
                        source_key: None,
                    }],
                    sumi_application::app_database::QueuePlacement::Next,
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
            crate::local_actions::execute_and_refresh(&client, operation, vec![(id, target.title)])
                .await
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
            .children(self.picker.clone())
            .children(self.editor.clone())
            .child(crate::confirmation::Confirmation::new(
                "list-delete-file",
                self.pending.is_some(),
                if self.pending.as_ref().is_some_and(|pending| {
                    matches!(pending.operation, Operation::RemovePlaylist(_))
                }) {
                    crate::tr!("batch_toolbar.remove_from_playlist")
                } else {
                    crate::tr!("assets.delete_file")
                },
                self.pending.as_ref().map_or(String::new(), |t| {
                    if self.pending.as_ref().is_some_and(|pending| {
                        matches!(pending.operation, Operation::RemovePlaylist(_))
                    }) {
                        crate::tf!(
                            "list_actions.remove_from_this_playlist",
                            a0 = t.target.title
                        )
                    } else {
                        crate::tf!(
                            "liked.delete_from_disk_this_cannot_be_undone",
                            a0 = t.target.title
                        )
                    }
                }),
                self.focus.clone(),
                move |confirmed, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let pending = this.pending.take();
                        this.restore.restore_if_owned_by(&this.focus, window, cx);
                        if confirmed && let Some(pending) = pending {
                            this.remove(pending.operation, pending.target, cx);
                        }
                        cx.notify();
                    });
                },
            ))
    }
}

/// Collection owners supply guarded removal actions; the shared builder places
/// them between file actions and discovery, never before the song header.
pub fn menu(
    collection_actions: crate::menu::Menu,
    target: Target,
    client: Arc<Client>,
    actions: WeakEntity<ListActions>,
    cx: &App,
) -> crate::menu::Menu {
    use crate::{
        assets::Icon,
        menu::{Menu, MenuItem},
        track_menu::Action,
    };
    let covers = client.covers.clone();
    let artwork_key = target.artwork_key.clone();
    let mut menu =
        Menu::default().header(target.title.clone(), target.artist.clone(), move |window| {
            artwork_key
                .as_deref()
                .and_then(|key| covers.get(key, 36., window))
        });
    let mut playback = Menu::default();
    if target.item.is_none()
        && let Some(path) = target.path.clone()
    {
        let play = client.clone();
        let next = actions.clone();
        let next_path = path.clone();
        playback = playback
            .item(
                MenuItem::new(crate::tr!("assets.play"))
                    .icon(Icon::Play)
                    .on_click(move |_, _, _| {
                        play.send(Command::Load {
                            path: path.clone(),
                            source_key: None,
                        })
                    }),
            )
            .item(
                MenuItem::new(crate::tr!("daily.play_next"))
                    .icon(Icon::ListEnd)
                    .on_click(move |_, _, cx| {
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
        playback = playback
            .item(
                MenuItem::new(crate::tr!("assets.play"))
                    .icon(Icon::Play)
                    .on_click(move |_, _, _| match &item {
                        TrackRef::Local(id) => play.send(Command::PlayLibrary {
                            ids: vec![id.clone()],
                            start: id.clone(),
                        }),
                        TrackRef::Online(id) => play.play_online(*id),
                    }),
            )
            .item(
                MenuItem::new(crate::tr!("daily.play_next"))
                    .icon(Icon::ListEnd)
                    .on_click(move |_, _, cx| match &next_item {
                        TrackRef::Local(id) => {
                            next.send(Command::EnqueueNextMedia(vec![id.clone()]))
                        }
                        TrackRef::Online(_) => {
                            if let Some(entry) = target_online.clone() {
                                let _ = next_actions
                                    .update(cx, |actions, cx| actions.enqueue(entry, cx));
                            }
                        }
                    }),
            );
    }

    let context = crate::track_menu::Context {
        title: target.title.clone(),
        track_id: match target.item {
            Some(TrackRef::Online(id)) => Some(id),
            _ => None,
        },
        can_add: target.item.is_some(),
        player_actions: true,
        local_actions: target.path.is_some(),
        local_path: target.path.clone(),
        media_id: match &target.item {
            Some(TrackRef::Local(id)) if target.can_delete_file => Some(id.clone()),
            _ => None,
        },
        copy_label: crate::tr!("list_actions.copy_title"),
    };
    let handler_actions = actions.clone();
    let handler_target = target.clone();
    let mut sections = crate::track_menu::Sections::new(&context, move |action, window, cx| {
        let _ = handler_actions.update(cx, |a, cx| {
            a.action(action, handler_target.clone(), window, cx)
        });
    });
    menu = menu.group(playback);
    if let Some(add) = sections.take(Action::AddToPlaylist) {
        menu = menu.group(Menu::default().item(add));
    }
    let mut files = Menu::default();
    for kind in [Action::OpenLocation, Action::CopyFile, Action::CopyPath] {
        if let Some(item) = sections.take(kind) {
            files = files.item(item);
        }
    }
    if target.can_edit_metadata
        && target.path.is_some()
        && let Some(TrackRef::Local(id)) = target.item.clone()
    {
        let editor = actions.clone();
        files = files.item(
            MenuItem::new(crate::tr!("batch_toolbar.edit_metadata"))
                .icon(Icon::SquarePen)
                .on_click(move |_, window, cx| {
                    let _ = editor.update(cx, |actions, cx| {
                        actions.edit_tags(vec![id.clone()], window, cx)
                    });
                }),
        );
    }
    menu = menu.group(files);
    if let Some(entry) = &target.online {
        menu = menu.group(crate::downloads::menu(Menu::default(), entry, cx));
    }
    let mut removals = collection_actions;
    if matches!(target.item, Some(TrackRef::Local(_))) {
        if let Some(id) = target.playlist.clone() {
            let action = actions.clone();
            let t = target.clone();
            removals = removals.item(
                MenuItem::new(crate::tr!("batch_toolbar.remove_from_playlist"))
                    .icon(Icon::ListMinus)
                    .on_click(move |_, window, cx| {
                        let _ = action.update(cx, |a, cx| {
                            if a.work.is_none() {
                                a.pending = Some(PendingConfirmation {
                                    target: t.clone(),
                                    operation: Operation::RemovePlaylist(id.clone()),
                                });
                                a.restore.capture(window, cx);
                                window.focus(&a.focus, cx);
                                cx.notify();
                            }
                        });
                    }),
            );
        }
        let action = actions.clone();
        let t = target.clone();
        removals = removals.item(
            MenuItem::new(crate::tr!("batch_toolbar.remove_from_library"))
                .icon(Icon::ListMinus)
                .on_click(move |_, _, cx| {
                    let _ = action.update(cx, |a, cx| {
                        a.remove(Operation::RemoveLibrary, t.clone(), cx)
                    });
                }),
        );
    }
    if let Some(delete) = sections.take(Action::DeleteFile) {
        removals = removals.item(delete);
    }
    menu = menu.group(removals);
    let discovery = sections.append_primary(Menu::default());
    menu.group(sections.append_more(discovery))
}
