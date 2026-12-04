use crate::assets::Icon;
use crate::menu::{Menu, MenuItem};
use gpui_kit::*;
use std::rc::Rc;
use sumi_application::TrackId;

type ActionHandler = Rc<dyn Fn(Action, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    AddToPlaylist,
    Comments,
    CopyFile,
    CopyTitle,
    CopyId,
    SearchSame,
    Share,
    OpenLocation,
    CopyPath,
    DeleteFile,
}

#[derive(Clone)]
pub(crate) struct Context {
    pub title: String,
    pub track_id: Option<TrackId>,
    pub can_add: bool,
    pub player_actions: bool,
    pub local_actions: bool,
    pub local_path: Option<String>,
    pub copy_source: Option<crate::file_clipboard::Source>,
    pub media_id: Option<String>,
    pub copy_label: &'static str,
}

pub(crate) fn build(
    menu: Menu,
    context: Context,
    handler: impl Fn(Action, &mut Window, &mut App) + 'static,
) -> Menu {
    let sections = Sections::new(&context, handler);
    let menu = sections.append_primary(menu);
    sections.append_more(menu)
}

/// Shared actions are built once. Lists can place collection mutations between
/// primary file actions and the trailing information submenu.
pub(crate) struct Sections {
    primary: Vec<(Action, MenuItem)>,
    more: Option<MenuItem>,
}

impl Sections {
    pub(crate) fn new(
        context: &Context,
        handler: impl Fn(Action, &mut Window, &mut App) + 'static,
    ) -> Self {
        let handler: ActionHandler = Rc::new(handler);
        let mut primary = Vec::new();
        let mut more = Menu::default();
        let mut has_more = false;
        for action in available_actions(context) {
            let (label, icon) = action_label(action, context);
            let item = menu_item(label, icon, action, &handler);
            if matches!(action, Action::CopyTitle | Action::CopyId | Action::Share) {
                more = more.item(item);
                has_more = true;
            } else {
                primary.push((action, item));
            }
        }
        Self {
            primary,
            more: has_more.then(|| {
                MenuItem::new(crate::tr!("assets.more_77"))
                    .icon(Icon::MoreHorizontal)
                    .submenu(more)
            }),
        }
    }

    pub(crate) fn take(&mut self, action: Action) -> Option<MenuItem> {
        let index = self.primary.iter().position(|(kind, _)| *kind == action)?;
        Some(self.primary.remove(index).1)
    }

    pub(crate) fn append_primary(&self, mut menu: Menu) -> Menu {
        for (action, item) in &self.primary {
            if *action == Action::SearchSame && context_has_file_action(&self.primary) {
                menu = menu.separator();
            }
            menu = menu.item(item.clone());
        }
        menu
    }

    pub(crate) fn append_more(self, menu: Menu) -> Menu {
        match self.more {
            Some(item) => menu.item(item),
            None => menu,
        }
    }
}

fn context_has_file_action(items: &[(Action, MenuItem)]) -> bool {
    items.iter().any(|(action, _)| {
        matches!(
            action,
            Action::OpenLocation | Action::CopyFile | Action::CopyPath | Action::DeleteFile
        )
    })
}

fn action_label(action: Action, context: &Context) -> (&'static str, Icon) {
    match action {
        Action::AddToPlaylist => (crate::tr!("assets.add_to_playlist"), Icon::ListPlus),
        Action::Comments => (crate::tr!("player.song_comments"), Icon::MessageCircle),
        Action::CopyFile => (crate::tr!("player.copy_song_file"), Icon::Copy),
        Action::CopyTitle => (context.copy_label, Icon::Copy),
        Action::CopyId => (crate::tr!("player.copy_song_id"), Icon::Copy),
        Action::SearchSame => (crate::tr!("player.search_by_name"), Icon::Search),
        Action::Share => (crate::tr!("player.share_song_link"), Icon::Copy),
        Action::OpenLocation => (crate::tr!("player.open_location"), Icon::FolderOpen),
        Action::CopyPath => (crate::tr!("player.copy_file_path"), Icon::Copy),
        Action::DeleteFile => (crate::tr!("assets.delete_file"), Icon::Trash),
    }
}

fn menu_item(label: &'static str, icon: Icon, action: Action, handler: &ActionHandler) -> MenuItem {
    let handler = handler.clone();
    MenuItem::new(label)
        .icon(icon)
        .on_click(move |_, window, cx| handler(action, window, cx))
}

pub(crate) fn available_actions(context: &Context) -> Vec<Action> {
    let mut actions = Vec::with_capacity(10);
    if context.can_add {
        actions.push(Action::AddToPlaylist);
    }
    if context.local_actions && context.local_path.is_some() {
        actions.push(Action::OpenLocation);
    }
    if cfg!(windows) && context.copy_source.is_some() {
        actions.push(Action::CopyFile);
    }
    if context.local_actions && context.local_path.is_some() {
        actions.push(Action::CopyPath);
        if context.media_id.is_some() {
            actions.push(Action::DeleteFile);
        }
    }
    if context.player_actions && !context.title.trim().is_empty() {
        actions.extend([Action::SearchSame, Action::Comments]);
    }
    if !context.title.trim().is_empty() {
        actions.push(Action::CopyTitle);
    }
    if context.track_id.is_some() {
        actions.push(Action::CopyId);
    }
    if context.track_id.is_some() {
        actions.push(Action::Share);
    }
    actions
}

pub(crate) fn player_action(
    action: Action,
    title: String,
    artist: String,
    track_id: Option<TrackId>,
) -> Option<crate::actions::Action> {
    if title.trim().is_empty() {
        return None;
    }

    match action {
        Action::Comments => Some(crate::actions::Action::SongComments {
            title,
            artist,
            track_id,
        }),
        Action::SearchSame => {
            let provider = match track_id.map(|id| id.provider()) {
                Some("qq") => sumi_application::application::catalog::Provider::Qq,
                Some("kugou") => sumi_application::application::catalog::Provider::Kugou,
                _ => sumi_application::application::catalog::Provider::Ncm,
            };
            Some(crate::actions::Action::Navigate(
                crate::navigation::Route::Search(title, crate::ncm::Kind::Song, provider),
            ))
        }
        _ => None,
    }
}

pub(crate) fn clipboard_value(
    action: Action,
    title: &str,
    track_id: Option<TrackId>,
) -> Option<String> {
    match action {
        Action::CopyTitle => Some(title.to_owned()),
        Action::CopyId => track_id.map(|id| id.to_string()),
        Action::Share => track_id.map(share_url),
        _ => None,
    }
}

fn share_url(id: TrackId) -> String {
    match id {
        TrackId::Ncm(id) => format!("https://music.163.com/#/song?id={id}"),
        TrackId::Qq(_) => format!("https://y.qq.com/n/ryqq_v2/songDetail/{}", id.local()),
        TrackId::Kugou(_) => format!("https://www.kugou.com/mixsong/{}.html", id.local()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Context, available_actions};
    use sumi_application::TrackId;

    #[test]
    fn local_and_online_tracks_expose_only_supported_actions() {
        let local = available_actions(&Context {
            title: "Local".into(),
            track_id: None,
            can_add: true,
            player_actions: true,
            local_actions: false,
            local_path: None,
            copy_source: None,
            media_id: None,
            copy_label: "复制歌曲名称",
        });
        assert_eq!(
            local,
            [
                Action::AddToPlaylist,
                Action::SearchSame,
                Action::Comments,
                Action::CopyTitle,
            ]
        );

        let online = available_actions(&Context {
            title: "Online".into(),
            track_id: Some(TrackId::Ncm(42)),
            can_add: true,
            player_actions: true,
            local_actions: false,
            local_path: None,
            copy_source: None,
            media_id: None,
            copy_label: "复制歌曲名称",
        });
        assert!(online.contains(&Action::CopyId));
        assert!(online.contains(&Action::Share));
        for track_id in [
            "qq:001qvvgF38HVc4".parse().unwrap(),
            "kugou:98eb07ad8eaf74bf56dece55518ad63e".parse().unwrap(),
        ] {
            let online = available_actions(&Context {
                title: "Online".into(),
                track_id: Some(track_id),
                can_add: true,
                player_actions: true,
                local_actions: false,
                local_path: None,
                copy_source: None,
                media_id: None,
                copy_label: "复制歌曲名称",
            });
            assert!(online.contains(&Action::Share));
        }
    }

    #[test]
    fn local_file_actions_require_a_real_path_and_media_identity() {
        let local = available_actions(&Context {
            title: "Local".into(),
            track_id: None,
            can_add: true,
            player_actions: true,
            local_actions: true,
            local_path: Some("C:/Music/local.flac".into()),
            copy_source: Some(crate::file_clipboard::Source::Local(
                "C:/Music/local.flac".into(),
            )),
            media_id: Some("media-1".into()),
            copy_label: "复制歌曲名称",
        });

        let mut expected = vec![Action::AddToPlaylist, Action::OpenLocation];
        if cfg!(windows) {
            expected.push(Action::CopyFile);
        }
        expected.extend([
            Action::CopyPath,
            Action::DeleteFile,
            Action::SearchSame,
            Action::Comments,
            Action::CopyTitle,
        ]);
        assert_eq!(local, expected);
    }

    #[test]
    fn empty_title_does_not_expose_noop_player_actions() {
        let actions = available_actions(&Context {
            title: "  ".into(),
            track_id: None,
            can_add: false,
            player_actions: true,
            local_actions: true,
            local_path: None,
            copy_source: None,
            media_id: None,
            copy_label: "复制歌曲名称",
        });

        assert!(actions.is_empty());
    }

    #[test]
    fn clipboard_values_use_canonical_ids_and_provider_specific_share_links() {
        assert_eq!(
            super::clipboard_value(Action::CopyId, "Song", Some(TrackId::Ncm(42))),
            Some("ncm:42".into())
        );
        assert_eq!(
            super::clipboard_value(
                Action::CopyId,
                "Song",
                Some("qq:001qvvgF38HVc4".parse().unwrap())
            ),
            Some("qq:001qvvgF38HVc4".into())
        );
        assert_eq!(
            super::clipboard_value(Action::Share, "Song", Some(TrackId::Ncm(42))),
            Some("https://music.163.com/#/song?id=42".into())
        );
        assert_eq!(
            super::clipboard_value(
                Action::Share,
                "Song",
                Some("qq:001qvvgF38HVc4".parse().unwrap())
            ),
            Some("https://y.qq.com/n/ryqq_v2/songDetail/001qvvgF38HVc4".into())
        );
        assert_eq!(
            super::clipboard_value(
                Action::Share,
                "Song",
                Some("kugou:98eb07ad8eaf74bf56dece55518ad63e".parse().unwrap())
            ),
            Some("https://www.kugou.com/mixsong/98eb07ad8eaf74bf56dece55518ad63e.html".into())
        );
    }

    #[test]
    fn player_actions_keep_daily_track_identity_and_provider() {
        let comments = super::player_action(
            Action::Comments,
            "Song".into(),
            "Artist".into(),
            Some(TrackId::Ncm(42)),
        );
        assert!(matches!(
            comments,
            Some(crate::actions::Action::SongComments {
                title,
                artist,
                track_id: Some(TrackId::Ncm(42)),
            }) if title == "Song" && artist == "Artist"
        ));

        let search = super::player_action(
            Action::SearchSame,
            "Song".into(),
            "Artist".into(),
            Some("qq:001qvvgF38HVc4".parse().unwrap()),
        );
        assert!(matches!(
            search,
            Some(crate::actions::Action::Navigate(crate::navigation::Route::Search(
                title,
                crate::ncm::Kind::Song,
                sumi_application::application::catalog::Provider::Qq,
            ))) if title == "Song"
        ));
        assert!(super::player_action(Action::Comments, " ".into(), String::new(), None).is_none());
    }

    #[test]
    fn local_file_without_library_identity_can_be_copied_but_not_deleted() {
        let actions = available_actions(&Context {
            title: "Cached".into(),
            track_id: Some(TrackId::Ncm(42)),
            can_add: true,
            player_actions: true,
            local_actions: true,
            local_path: Some("C:/Cache/42.flac".into()),
            copy_source: Some(crate::file_clipboard::Source::Local(
                "C:/Cache/42.flac".into(),
            )),
            media_id: None,
            copy_label: "复制歌曲名称",
        });

        assert_eq!(actions.contains(&Action::CopyFile), cfg!(windows));
        assert!(!actions.contains(&Action::DeleteFile));
    }

    #[test]
    fn downloaded_online_tracks_can_be_copied_without_exposing_local_path_actions() {
        let actions = available_actions(&Context {
            title: "Downloaded".into(),
            track_id: Some(TrackId::Ncm(42)),
            can_add: true,
            player_actions: true,
            local_actions: false,
            local_path: None,
            copy_source: Some(crate::file_clipboard::Source::Downloaded(TrackId::Ncm(42))),
            media_id: None,
            copy_label: "复制歌曲名称",
        });

        assert_eq!(actions.contains(&Action::CopyFile), cfg!(windows));
        assert!(!actions.contains(&Action::OpenLocation));
        assert!(!actions.contains(&Action::CopyPath));
        assert!(!actions.contains(&Action::DeleteFile));
    }
}
