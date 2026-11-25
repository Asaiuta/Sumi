//! Shared track-selection actions; each collection owns the operation itself.
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, tint},
    typography::label,
};
use gpui_kit::{prelude::FluentBuilder, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    SelectAll,
    Invert,
    EnqueueNext,
    AddToPlaylist,
    EditTags,
    Delete,
    RemoveLibrary,
    RemovePlaylist,
    Exit,
    Download,
}

#[derive(Clone, Copy)]
pub struct BatchAction {
    pub id: &'static str,
    pub label: &'static str,
    pub glyph: Option<Icon>,
    pub action: Action,
    pub destructive: bool,
}

pub const TRACK_ACTIONS: [BatchAction; 2] = [
    BatchAction {
        id: "batch-enqueue",
        label: "assets.add_to_queue",
        glyph: Some(Icon::ListEnd),
        action: Action::EnqueueNext,
        destructive: false,
    },
    BatchAction {
        id: "batch-playlist",
        label: "assets.add_to_playlist",
        glyph: Some(Icon::ListPlus),
        action: Action::AddToPlaylist,
        destructive: false,
    },
];

pub const DOWNLOAD: BatchAction = BatchAction {
    id: "batch-download",
    label: "batch_toolbar.batch_download",
    glyph: Some(Icon::Download),
    action: Action::Download,
    destructive: false,
};

pub const LOCAL_ACTIONS: [BatchAction; 5] = [
    TRACK_ACTIONS[0],
    TRACK_ACTIONS[1],
    BatchAction {
        id: "batch-remove-library",
        label: "batch_toolbar.remove_from_library",
        glyph: Some(Icon::Trash),
        action: Action::RemoveLibrary,
        destructive: true,
    },
    BatchAction {
        id: "batch-delete",
        label: "assets.delete_file",
        glyph: Some(Icon::Trash),
        action: Action::Delete,
        destructive: true,
    },
    BatchAction {
        id: "batch-tags",
        label: "batch_toolbar.edit_metadata",
        glyph: None,
        action: Action::EditTags,
        destructive: false,
    },
];

pub const CLOUD_ACTIONS: [BatchAction; 3] = [
    TRACK_ACTIONS[0],
    TRACK_ACTIONS[1],
    BatchAction {
        id: "batch-delete",
        label: "assets.remove_from_cloud",
        glyph: Some(Icon::CloudOff),
        action: Action::Delete,
        destructive: true,
    },
];

pub const PLAYLIST_ACTIONS: [BatchAction; 6] = [
    TRACK_ACTIONS[0],
    TRACK_ACTIONS[1],
    BatchAction {
        id: "batch-remove-playlist",
        label: "batch_toolbar.remove_from_playlist",
        glyph: Some(Icon::Trash),
        action: Action::RemovePlaylist,
        destructive: true,
    },
    LOCAL_ACTIONS[2],
    LOCAL_ACTIONS[3],
    LOCAL_ACTIONS[4],
];

pub struct BatchToolbar<'a> {
    pub count: usize,
    pub all: bool,
    pub busy: bool,
    pub actions: &'a [BatchAction],
}
impl BatchToolbar<'_> {
    pub fn render<T: 'static>(
        self,
        window: &mut Window,
        cx: &mut Context<T>,
        handle: fn(&mut T, Action, &mut Window, &mut Context<T>),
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
            let _ = view.update(cx, |this, cx| handle(this, Action::SelectAll, window, cx));
            cx.stop_propagation();
        });
        let button = |id, text, glyph: Option<Icon>, action| {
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
                            Action::Invert,
                        )
                        .disabled(disabled),
                    )
                    .children(self.actions.iter().map(|item| {
                        button(
                            item.id,
                            crate::i18n::text(item.label),
                            item.glyph,
                            item.action,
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
                Action::Exit,
            ))
    }
}
