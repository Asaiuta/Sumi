//! Shared track-selection actions; each collection owns the operation itself.
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, tint},
    selection::SelectionCommand,
    typography::label,
};
use gpui_kit::{prelude::FluentBuilder, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarCommand<A> {
    Selection(SelectionCommand),
    Action(A),
}

#[derive(Clone, Copy)]
pub struct BatchAction<A> {
    pub id: &'static str,
    pub label: &'static str,
    pub glyph: Option<Icon>,
    pub action: A,
    pub destructive: bool,
}

pub const fn enqueue_next<A>(action: A) -> BatchAction<A> {
    BatchAction {
        id: "batch-enqueue",
        label: "assets.add_to_queue",
        glyph: Some(Icon::ListEnd),
        action,
        destructive: false,
    }
}

pub const fn add_to_playlist<A>(action: A) -> BatchAction<A> {
    BatchAction {
        id: "batch-playlist",
        label: "assets.add_to_playlist",
        glyph: Some(Icon::ListPlus),
        action,
        destructive: false,
    }
}

pub const fn download<A>(action: A) -> BatchAction<A> {
    BatchAction {
        id: "batch-download",
        label: "batch_toolbar.batch_download",
        glyph: Some(Icon::Download),
        action,
        destructive: false,
    }
}

pub const fn remove_from_library<A>(action: A) -> BatchAction<A> {
    BatchAction {
        id: "batch-remove-library",
        label: "batch_toolbar.remove_from_library",
        glyph: Some(Icon::Trash),
        action,
        destructive: true,
    }
}

pub const fn delete_file<A>(action: A) -> BatchAction<A> {
    BatchAction {
        id: "batch-delete",
        label: "assets.delete_file",
        glyph: Some(Icon::Trash),
        action,
        destructive: true,
    }
}

pub const fn delete_cloud<A>(action: A) -> BatchAction<A> {
    BatchAction {
        id: "batch-delete",
        label: "assets.remove_from_cloud",
        glyph: Some(Icon::CloudOff),
        action,
        destructive: true,
    }
}

pub const fn remove_from_playlist<A>(action: A) -> BatchAction<A> {
    BatchAction {
        id: "batch-remove-playlist",
        label: "batch_toolbar.remove_from_playlist",
        glyph: Some(Icon::Trash),
        action,
        destructive: true,
    }
}

pub const fn edit_tags<A>(action: A) -> BatchAction<A> {
    BatchAction {
        id: "batch-tags",
        label: "batch_toolbar.edit_metadata",
        glyph: None,
        action,
        destructive: false,
    }
}

pub const fn track_actions<A>(enqueue: A, playlist: A) -> [BatchAction<A>; 2] {
    [enqueue_next(enqueue), add_to_playlist(playlist)]
}

pub const fn local_actions<A>(
    enqueue: A,
    playlist: A,
    remove_library: A,
    delete: A,
    edit: A,
) -> [BatchAction<A>; 5] {
    [
        enqueue_next(enqueue),
        add_to_playlist(playlist),
        remove_from_library(remove_library),
        delete_file(delete),
        edit_tags(edit),
    ]
}

pub const fn playlist_actions<A>(
    enqueue: A,
    playlist: A,
    remove_playlist: A,
    remove_library: A,
    delete: A,
    edit: A,
) -> [BatchAction<A>; 6] {
    [
        enqueue_next(enqueue),
        add_to_playlist(playlist),
        remove_from_playlist(remove_playlist),
        remove_from_library(remove_library),
        delete_file(delete),
        edit_tags(edit),
    ]
}

pub const fn cloud_actions<A>(enqueue: A, playlist: A, delete: A) -> [BatchAction<A>; 3] {
    [
        enqueue_next(enqueue),
        add_to_playlist(playlist),
        delete_cloud(delete),
    ]
}

pub struct BatchToolbar<'a, A> {
    pub count: usize,
    pub all: bool,
    pub busy: bool,
    pub actions: &'a [BatchAction<A>],
}
impl<A: Copy + 'static> BatchToolbar<'_, A> {
    pub fn render<T: 'static>(
        self,
        window: &mut Window,
        cx: &mut Context<T>,
        handle: fn(&mut T, ToolbarCommand<A>, &mut Window, &mut Context<T>),
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
        let disabled = self.count == 0 || self.busy;
        let separator = || {
            div()
                .w(px(1.))
                .h(px(16.))
                .flex_shrink_0()
                .bg(tint(colors.ink, 0.1))
        };
        let select_all = crate::controls::checkbox(
            "batch-select-all",
            crate::tr!("batch_toolbar.select_all_tracks"),
            self.all,
            self.count > 0 && !self.all,
            window,
            cx,
        )
        .on_change(move |_, _, window, cx| {
            let _ = view.update(cx, |this, cx| {
                handle(
                    this,
                    ToolbarCommand::Selection(SelectionCommand::SelectAll),
                    window,
                    cx,
                )
            });
            cx.stop_propagation();
        });
        let button = |id, text, glyph: Option<Icon>, action: ToolbarCommand<A>| {
            ActionButton::labeled(id, text, 32.)
                .when_some(glyph, |button, icon| button.icon(icon))
                .glyph(16.)
                .fill(0.)
                .hover_fill(0.08)
                .on_click(cx.listener(move |this, _, window, cx| handle(this, action, window, cx)))
        };
        div()
            .h(px(40.))
            .flex_shrink_0()
            .mx(px(12.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(14.))
            .child(
                div()
                    .w(px(32.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(select_all),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(colors.muted))
                    .child(label(crate::tf!("batch_toolbar.selected", a0 = self.count))),
            )
            .child(separator())
            .child(
                div()
                    .id("batch-actions-scroll")
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        button(
                            "batch-invert",
                            crate::tr!("assets.invert"),
                            Some(Icon::ArrowLeftRight),
                            ToolbarCommand::Selection(SelectionCommand::Invert),
                        )
                        .disabled(disabled),
                    )
                    .children(self.actions.iter().map(|item| {
                        button(
                            item.id,
                            crate::i18n::text(item.label),
                            item.glyph,
                            ToolbarCommand::Action(item.action),
                        )
                        .when(item.destructive, |button| {
                            button.tonal(tokens::ERROR).fill(0.).hover_fill(0.1)
                        })
                        .disabled(disabled)
                    })),
            )
            .child(separator())
            .child(button(
                "batch-exit",
                crate::tr!("batch_toolbar.exit"),
                Some(Icon::Close),
                ToolbarCommand::Selection(SelectionCommand::Exit),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{cloud_actions, local_actions, playlist_actions, track_actions};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum TestAction {
        Enqueue,
        Playlist,
        RemovePlaylist,
        RemoveLibrary,
        Delete,
        Edit,
    }

    #[test]
    fn each_toolbar_surface_lists_only_its_supported_actions_in_order() {
        let tracks = track_actions(TestAction::Enqueue, TestAction::Playlist);
        assert_eq!(
            tracks.map(|action| action.action),
            [TestAction::Enqueue, TestAction::Playlist]
        );

        let local = local_actions(
            TestAction::Enqueue,
            TestAction::Playlist,
            TestAction::RemoveLibrary,
            TestAction::Delete,
            TestAction::Edit,
        );
        assert_eq!(
            local.map(|action| action.action),
            [
                TestAction::Enqueue,
                TestAction::Playlist,
                TestAction::RemoveLibrary,
                TestAction::Delete,
                TestAction::Edit,
            ]
        );

        let playlist = playlist_actions(
            TestAction::Enqueue,
            TestAction::Playlist,
            TestAction::RemovePlaylist,
            TestAction::RemoveLibrary,
            TestAction::Delete,
            TestAction::Edit,
        );
        assert_eq!(
            playlist.map(|action| action.action),
            [
                TestAction::Enqueue,
                TestAction::Playlist,
                TestAction::RemovePlaylist,
                TestAction::RemoveLibrary,
                TestAction::Delete,
                TestAction::Edit,
            ]
        );

        let cloud = cloud_actions(
            TestAction::Enqueue,
            TestAction::Playlist,
            TestAction::Delete,
        );
        assert_eq!(
            cloud.map(|action| action.action),
            [
                TestAction::Enqueue,
                TestAction::Playlist,
                TestAction::Delete
            ]
        );
    }
}
