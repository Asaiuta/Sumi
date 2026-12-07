use super::*;
use crate::formatting::format_bytes;
use crate::menu::{ContextMenuExt, MenuItem};
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, tint},
    typography::label,
};
use gpui_kit::prelude::FluentBuilder;
impl CloudView {
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
        let batch_disabled = self.tracks.is_empty() || self.mutation.is_some();
        div()
            .px(px(20.))
            .pt(px(8.))
            .pb(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .h(px(36.))
                    .mb(px(16.))
                    .flex()
                    .items_end()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::BOLD)
                            .child(label(crate::tr!("assets.my_cloud"))),
                    )
                    .when(self.user.is_some() && self.count > 0, |el| {
                        el.child(self.summary(window, cx))
                    }),
            )
            .child(
                div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        ActionButton::labeled("cloud-play", crate::tr!("cloud.play_all"), 36.)
                            .icon(Icon::Play)
                            .tonal(colors.accent)
                            .round()
                            .glyph(18.)
                            .disabled(
                                self.tracks.is_empty()
                                    || self.loading
                                    || self.more
                                    || self.prepare.is_some(),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.play_all(cx))),
                    )
                    .child(
                        ActionButton::labeled("cloud-upload", crate::tr!("assets.upload"), 36.)
                            .icon(Icon::CloudUpload)
                            .round()
                            .glyph(18.)
                            .disabled(self.user.is_none())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_upload(window, cx)),
                            ),
                    )
                    .child(
                        crate::theme::circle(
                            "cloud-more",
                            "assets.more",
                            Icon::MoreHorizontal,
                            36.,
                            colors.ink,
                        )
                        .glyph(18.)
                        .fill(0.12)
                        .hover_fill(0.18)
                        .disabled(self.user.is_none())
                        .dropdown_menu(move |menu, _, _| {
                            let view = view.clone();
                            let batch = view.clone();
                            menu.item(
                                MenuItem::new(crate::tr!("cloud.refresh_cache"))
                                    .icon(Icon::Refresh)
                                    .on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |this, cx| this.refresh(cx));
                                    }),
                            )
                            .item(
                                MenuItem::new(crate::tr!("cloud.batch_manage"))
                                    .disabled(batch_disabled)
                                    .icon(Icon::ListChecks)
                                    .on_click(move |_, _, cx| {
                                        let _ = batch.update(cx, |this, cx| {
                                            this.selection.enter();
                                            cx.notify();
                                        });
                                    }),
                            )
                        }),
                    )
                    .child(div().flex_1())
                    .child(crate::filter_input::filter_input(
                        "cloud-filter",
                        &self.input,
                        false,
                        window,
                        cx,
                    )),
            )
    }
    fn summary(&self, window: &mut Window, cx: &mut App) -> Div {
        let colors = crate::theme::colors(cx);
        div()
            .mb(px(3.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(tint(colors.muted, 0.5))
            .child(icon(Icon::Cloud, 14., colors.muted).opacity(0.5))
            .child(label(crate::tf!("cloud.tracks", a0 = self.count)))
            .when(self.capacity > 0, |el| {
                let fraction = gpui_kit::base::motion::transition(
                    "cloud-capacity",
                    (self.used as f32 / self.capacity as f32).clamp(0., 1.),
                    crate::controls::standard(300),
                    window,
                    cx,
                );
                el.child(
                    svg()
                        .path(Icon::HardDrive.path())
                        .size(px(14.))
                        .ml(px(12.))
                        .mr(px(4.))
                        .text_color(tint(colors.muted, 0.5)),
                )
                .child(
                    div()
                        .w(px(80.))
                        .h(px(6.))
                        .rounded_full()
                        .bg(tint(colors.ink, 0.1))
                        .child(
                            div()
                                .w(relative(fraction))
                                .h_full()
                                .rounded_full()
                                .bg(rgb(colors.accent)),
                        ),
                )
                .child(div().ml(px(4.)).text_size(px(12.)).child(format!(
                    "{} / {}",
                    format_bytes(self.used),
                    format_bytes(self.capacity)
                )))
            })
    }
    fn empty(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        use crate::surface::ContentState;
        if self.user.is_some()
            && !self.loading
            && self.error.is_none()
            && !self.input.read(cx).value().trim().is_empty()
        {
            let opacity = ContentState::Empty.opacity(window, cx);
            return crate::surface::no_matching_songs(cx).opacity(opacity);
        }
        if self.user.is_some() && self.loading && self.error.is_none() {
            let opacity = ContentState::Loading.opacity(window, cx);
            return crate::surface::loading(crate::tr!("cloud.loading"), cx).opacity(opacity);
        }
        let message = self.error.clone().unwrap_or_else(|| {
            if self.user.is_none() {
                crate::tr!("cloud.sign_in_to_view_your_cloud_library")
            } else {
                crate::tr!("cloud.your_cloud_library_is_empty")
            }
            .into()
        });
        let failed = self.error.is_some();
        let content = div().child(label(message)).when(failed, |el| {
            el.child(
                ActionButton::labeled("cloud-retry", crate::tr!("cloud.retry"), 32.)
                    .icon(Icon::Refresh)
                    .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
            )
        });
        let state = if failed {
            ContentState::Error
        } else {
            ContentState::Empty
        };
        let opacity = state.opacity(window, cx);
        crate::surface::state(Some(Icon::Cloud), content, failed, cx).opacity(opacity)
    }
}

impl CloudView {
    fn list_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        crate::paged_list::footer(
            if self.loading {
                crate::tr!("cloud.loading")
            } else if self.error.is_some() {
                crate::tr!("cloud.could_not_load_click_to_retry")
            } else if self.more {
                crate::tr!("cloud.load_more")
            } else {
                crate::tr!("cloud.no_more")
            },
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
        .into_any_element()
    }

    fn track_row(
        &self,
        row: usize,
        current_song: Option<sumi_application::TrackId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = self.tracks[self.visible[row]].id;
        let actions = self.row_actions.downgrade();
        let client = self.client.clone();
        let revision = self.account_revision;
        let view = cx.entity().downgrade();
        let activate = cx.listener(move |this, _, _, cx| {
            if this.selection.active {
                this.toggle_row(row, cx);
            } else if let Some(scope) = this.client.row_play_scope(current_song == Some(id), cx) {
                this.play_row(row, scope, cx);
            }
        });
        let row_element = crate::online_track::presentation(
            &self.tracks[self.visible[row]],
            row,
            current_song,
            &self.client,
            crate::online_track::PresentationOptions {
                show_album: true,
                metadata_links: !self.selection.active,
            },
            window,
            cx,
        )
        .render_selection(
            self.selection
                .active
                .then(|| self.selected(&self.tracks[self.visible[row]])),
            window,
            cx,
            activate,
        );
        crate::online_track::selection_or_double_click(
            row_element,
            cx,
            |this| this.selection.active,
            move |this, cx| this.toggle_row(row, cx),
            move |this, cx| this.play_row(row, crate::preferences::PlayScope::List, cx),
        )
        .context_menu(move |menu, _, cx| {
            let target = view
                .read_with(cx, |this, _| {
                    this.visible
                        .get(row)
                        .and_then(|&index| this.tracks.get(index))
                        .filter(|entry| entry.id == id)
                        .map(crate::list_actions::Target::online)
                })
                .ok()
                .flatten();
            let Some(target) = target else {
                return menu;
            };
            let busy = view
                .read_with(cx, |this, _| this.mutation.is_some() || this.matching.open)
                .unwrap_or(true);
            let delete = view.clone();
            let title = target.title.clone();
            let view = view.clone();
            let menu = menu.item(
                MenuItem::new(crate::tr!("assets.remove_from_cloud"))
                    .icon(Icon::CloudOff)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        let _ = delete.update(cx, |this, cx| {
                            if this.account.read(cx).revision() == revision {
                                this.deletion.open(vec![(id, title.clone())], window, cx);
                                cx.notify();
                            }
                        });
                    }),
            );
            crate::list_actions::menu(menu, target, client.clone(), actions.clone(), cx).item(
                MenuItem::new(crate::tr!("cloud.match_track"))
                    .icon(Icon::Search)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if this.account.read(cx).revision() == revision {
                                this.open_match(id, window, cx);
                            }
                        });
                    }),
            )
        })
        .into_any_element()
    }
}

impl Render for CloudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::CLOUD);
        self.deletion.restore_pending_focus(window, cx);
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .child(self.row_actions.clone())
            .child(self.deletion_dialog(cx))
            .child(self.upload.clone())
            .child(self.match_dialog(window, cx));
        if self.visible.is_empty() {
            return page.child(self.empty(window, cx));
        }
        let count = self.visible.len();
        let current_song = self.current_song;
        self.scroll
            .sync(count, 1, px(crate::track_row::row_height(cx)));
        let opacity = crate::surface::ContentState::Results.opacity(window, cx);
        let heading = if self.selection.active {
            self.batch_toolbar(window, cx)
        } else {
            crate::track_row::heading_with(
                true,
                false,
                crate::track_sort::trigger("cloud", true, Self::filter, cx),
                cx,
            )
        };
        page.child(heading.opacity(opacity)).child(
            self.scroll
                .scroll_surface(
                    "cloud-scrollbar",
                    self.scroll
                        .render("cloud-list", cx, move |this, row, window, cx| {
                            if row == count {
                                return this.list_footer(cx);
                            }
                            this.track_row(row, current_song, window, cx)
                        }),
                    cx,
                )
                .opacity(opacity),
        )
    }
}
