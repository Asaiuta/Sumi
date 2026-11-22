use super::*;
use crate::menu::{ContextMenuExt, DropdownMenu, MenuItem};
use crate::model::format_bytes;
use crate::{
    assets::icon,
    controls::{ActionButton, tint},
    typography::label,
};
use gpui_kit::{component::Icon, prelude::FluentBuilder};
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
                        el.child(self.summary(cx))
                    }),
            )
            .child(
                div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        ActionButton::labeled(
                            "cloud-play",
                            crate::tr!("cloud.play_all"),
                            "assets.play",
                            36.,
                        )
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
                        ActionButton::labeled(
                            "cloud-upload",
                            crate::tr!("assets.upload"),
                            "assets.upload",
                            36.,
                        )
                        .round()
                        .glyph(18.)
                        .disabled(self.user.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.open_upload(window, cx))),
                    )
                    .child(
                        crate::theme::circle("cloud-more", "assets.more", 36., colors.ink)
                            .glyph(18.)
                            .fill(0.12)
                            .hover_fill(0.18)
                            .disabled(self.user.is_none())
                            .dropdown_menu(move |menu, _, _| {
                                let view = view.clone();
                                let batch = view.clone();
                                menu.item(
                                    MenuItem::new(crate::tr!("cloud.refresh_cache"))
                                        .icon(Icon::empty().path("icons/next/refresh.svg"))
                                        .on_click(move |_, _, cx| {
                                            let _ = view.update(cx, |this, cx| this.refresh(cx));
                                        }),
                                )
                                .item(
                                    MenuItem::new(crate::tr!("cloud.batch_manage"))
                                        .disabled(batch_disabled)
                                        .icon(Icon::empty().path("icons/next/list-checks.svg"))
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
    fn summary(&self, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        div()
            .mb(px(3.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(tint(colors.muted, 0.5))
            .child(icon("assets.my_cloud", 14., colors.muted).opacity(0.5))
            .child(label(crate::tf!("cloud.tracks", a0 = self.count)))
            .when(self.capacity > 0, |el| {
                el.child(
                    svg()
                        .path("icons/next/hard-drive.svg")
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
                                .w(relative(
                                    (self.used as f32 / self.capacity as f32).clamp(0., 1.),
                                ))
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
    fn empty(&self, cx: &mut Context<Self>) -> Div {
        if self.user.is_some() && !self.loading && self.error.is_none() && !self.query.is_empty() {
            return crate::surface::no_matching_songs(cx);
        }
        let colors = crate::theme::colors(cx);
        let message = self.error.clone().unwrap_or_else(|| {
            if self.user.is_none() {
                crate::tr!("cloud.sign_in_to_view_your_cloud_library")
            } else if self.loading {
                crate::tr!("cloud.loading")
            } else {
                crate::tr!("cloud.your_cloud_library_is_empty")
            }
            .into()
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_color(tint(colors.muted, 0.5))
                    .child(
                        icon("assets.my_cloud", 48., colors.muted)
                            .opacity(0.15)
                            .mb(px(12.)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .child(label(message)),
                    )
                    .when(self.error.is_some(), |el| {
                        el.child(
                            ActionButton::labeled(
                                "cloud-retry",
                                crate::tr!("cloud.retry"),
                                "assets.refresh",
                                32.,
                            )
                            .mt(px(12.))
                            .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                        )
                    }),
            )
    }
}

impl Render for CloudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .child(self.row_actions.clone())
            .child(self.picker.clone())
            .child(self.deletion_dialog(cx))
            .child(self.upload_dialog(window, cx))
            .child(self.match_dialog(window, cx));
        if self.visible.is_empty() {
            return page.child(self.empty(cx));
        }
        let count = self.visible.len();
        self.scroll
            .sync(count, 1, px(crate::track_row::row_height(cx)));
        page.child(if self.selection.active {
            self.batch_toolbar(window, cx)
        } else {
            crate::track_row::heading_with(
                true,
                false,
                crate::track_sort::trigger("cloud", true, Self::filter, cx),
                cx,
            )
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(div().size_full().pr(px(6.)).child(self.scroll.render(
                    "cloud-list",
                    cx,
                    move |this, row, window, cx| {
                        if row == count {
                            return crate::paged_list::footer(
                                if this.loading {
                                    crate::tr!("cloud.loading")
                                } else if this.error.is_some() {
                                    crate::tr!("cloud.could_not_load_click_to_retry")
                                } else {
                                    if this.more {
                                        crate::tr!("cloud.load_more")
                                    } else {
                                        crate::tr!("cloud.no_more")
                                    }
                                },
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
                            .into_any_element();
                        }
                        let song = this.client.playback.lock().ok().and_then(|p| p.track_id);
                        let id = this.tracks[this.visible[row]].id.track();
                        let target =
                            crate::list_actions::Target::online(&this.tracks[this.visible[row]]);
                        let actions = this.row_actions.downgrade();
                        let client = this.client.clone();
                        let revision = this.account_revision;
                        let view = cx.entity().downgrade();
                        let activate = cx.listener(move |this, _, _, cx| {
                            if this.selection.active {
                                this.toggle_row(row, cx);
                            } else if let Some(id) = this.tracks[this.visible[row]].id.track() {
                                this.client.send(crate::client::Command::PlayOnline(id));
                            }
                        });
                        crate::online_track::presentation(
                            &this.tracks[this.visible[row]],
                            row,
                            song,
                            &this.client,
                            crate::online_track::PresentationOptions {
                                show_album: true,
                                metadata_links: !this.selection.active,
                            },
                            window,
                            cx,
                        )
                        .render_selection(
                            this.selection
                                .active
                                .then(|| this.selected(&this.tracks[this.visible[row]])),
                            window,
                            cx,
                            activate,
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if this.selection.active {
                                this.toggle_row(row, cx);
                            } else if event.click_count() == 2
                                && let Some(id) = this.tracks[this.visible[row]].id.track()
                            {
                                this.client.send(crate::client::Command::PlayOnline(id));
                            }
                        }))
                        .context_menu(move |menu, _, cx| {
                            let busy = view
                                .read_with(cx, |this, _| {
                                    this.mutation.is_some() || this.matching.is_some()
                                })
                                .unwrap_or(true);
                            let delete = view.clone();
                            let title = target.title.clone();
                            let view = view.clone();
                            let menu = menu.item(
                                MenuItem::new(crate::tr!("assets.remove_from_cloud"))
                                    .disabled(busy || id.is_none())
                                    .on_click(move |_, window, cx| {
                                        let _ = delete.update(cx, |this, cx| {
                                            if this.account.read(cx).revision() == revision
                                                && let Some(id) = id
                                            {
                                                this.confirm = vec![(id, title.clone())];
                                                this.restore_focus = window.focused(cx);
                                                window.focus(&this.confirm_focus, cx);
                                                cx.notify();
                                            }
                                        });
                                    }),
                            );
                            crate::list_actions::menu(
                                menu,
                                target.clone(),
                                client.clone(),
                                actions.clone(),
                                cx,
                            )
                            .item(
                                MenuItem::new(crate::tr!("cloud.match_track"))
                                    .disabled(busy || id.is_none())
                                    .on_click(move |_, window, cx| {
                                        if let Some(id) = id {
                                            let _ = view.update(cx, |this, cx| {
                                                if this.account.read(cx).revision() == revision {
                                                    this.open_match(id, window, cx);
                                                }
                                            });
                                        }
                                    }),
                            )
                        })
                        .into_any_element()
                    },
                )))
                .child(
                    div().absolute().inset_0().child(
                        crate::controls::scrollbar(
                            &self.scroll.handle,
                            crate::theme::colors(cx).ink,
                        )
                        .viewport_from_layout(),
                    ),
                ),
        )
    }
}
