use super::drag::{self, Destination, Item};
use super::*;
use crate::modal::Presentation;
use gpui_kit::prelude::FluentBuilder;

impl Render for Config {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::modal::Presentation::sample("sidebar-config", self.open, window, cx);
        if !p.visible {
            return div().absolute().into_any_element();
        }

        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
        let open = self.open;
        let loading = self.loading;
        let mut navigation = div().flex().flex_col().gap(p.unit(10.));
        for (group_index, group) in self.nav_groups.iter().enumerate() {
            let group_id = group.id;
            let mut rows = div().flex().flex_col().gap(p.unit(6.));
            for (item_index, key) in group.keys.iter().enumerate() {
                let Some(item) = SidebarItem::from_key(key) else {
                    continue;
                };
                let hidden = self.hidden_keys.contains(key);
                let feature_off = (item == SidebarItem::Downloads
                    && !crate::downloads::enabled(cx))
                    || (item == SidebarItem::MediaSources
                        && !cx
                            .global::<crate::preferences::Preferences>()
                            .media_sources_enabled);
                let handle = drag::handle(
                    format!("sidebar-nav-drag-{key}").into(),
                    Item::Navigation(key.clone()),
                    item.label().to_owned(),
                    &view,
                    colors.muted,
                    p.scale,
                );
                let owner = view.clone();
                let visibility_key = key.clone();
                let visibility = crate::controls::ActionButton::new(
                    gpui_kit::ElementId::Name(
                        format!("sidebar-nav-visibility-{group_index}-{item_index}").into(),
                    ),
                    if hidden {
                        "sidebar.show_in_sidebar"
                    } else {
                        "sidebar.hide_from_sidebar"
                    },
                    if hidden { Icon::EyeOff } else { Icon::Eye },
                    26.,
                    colors.ink,
                )
                .glyph(14.)
                .scaled(p.scale)
                .fill(if hidden { 0.08 } else { 0.04 })
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.toggle_navigation_visibility(&visibility_key, cx)
                    });
                });
                rows = rows.child(drag::target(
                    div()
                        .id(gpui_kit::ElementId::Name(
                            format!("sidebar-nav-row-{group_id}-{item_index}").into(),
                        ))
                        .w_full()
                        .min_h(p.unit(38.))
                        .px(p.unit(10.))
                        .rounded(p.unit(8.))
                        .flex()
                        .items_center()
                        .gap(p.unit(12.))
                        .bg(tint(colors.ink, 0.04))
                        .child(handle)
                        .child(
                            crate::assets::icon(item.icon(), 18. * p.scale, colors.ink)
                                .opacity(if hidden { 0.4 } else { 0.8 }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .opacity(if hidden { 0.45 } else { 1. })
                                .child(crate::i18n::text(item.label())),
                        )
                        .when(feature_off, |row| {
                            row.child(
                                div()
                                    .text_size(p.unit(11.))
                                    .text_color(tint(colors.muted, 0.8))
                                    .child(crate::tr!("sidebar.feature_disabled")),
                            )
                        })
                        .when(item.pinned(), |row| row.child(div().size(p.unit(26.))))
                        .when(!item.pinned(), |row| row.child(visibility)),
                    Destination::Navigation(group_id, item_index),
                    &view,
                ));
            }

            let handle = drag::handle(
                format!("sidebar-group-drag-{group_id}").into(),
                Item::Group(group_id),
                crate::tf!("sidebar.group_number", n = group_index + 1),
                &view,
                colors.muted,
                p.scale,
            );
            let owner = view.clone();
            let show_name = crate::controls::ActionButton::new(
                gpui_kit::ElementId::Name(format!("sidebar-group-title-{group_id}").into()),
                "sidebar.toggle_group_name",
                if group.show_name {
                    Icon::Type
                } else {
                    Icon::TypeOff
                },
                26.,
                colors.ink,
            )
            .glyph(14.)
            .scaled(p.scale)
            .fill(if group.show_name { 0.12 } else { 0.04 })
            .on_click(move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.nav_groups[group_index].show_name =
                        !this.nav_groups[group_index].show_name;
                    cx.notify();
                });
            });
            let owner = view.clone();
            let remove = crate::controls::ActionButton::new(
                gpui_kit::ElementId::Name(format!("sidebar-group-remove-{group_id}").into()),
                "sidebar.remove_group",
                Icon::Trash,
                26.,
                colors.ink,
            )
            .glyph(14.)
            .scaled(p.scale)
            .fill(0.04)
            .disabled(self.nav_groups.len() <= 1)
            .on_click(move |_, window, cx| {
                let _ = owner.update(cx, |this, cx| this.remove_group(group_index, window, cx));
            });
            let name_input = div()
                .id(gpui_kit::ElementId::Name(
                    format!("sidebar-group-name-{group_id}").into(),
                ))
                .min_w(p.unit(80.))
                .flex_1()
                .child(
                    crate::text_input::TextInput::new(&group.name)
                        .h(p.unit(32.))
                        .w_full()
                        .px(p.unit(8.))
                        .rounded(p.unit(8.))
                        .bg(tint(colors.ink, 0.035))
                        .text_size(p.unit(12.))
                        .line_height(p.unit(16.)),
                );
            let group_card = div()
                .id(format!("sidebar-group-card-{group_id}"))
                .flex()
                .flex_col()
                .gap(p.unit(6.))
                .p(p.unit(8.))
                .rounded(p.unit(8.))
                .border(p.unit(1.))
                .border_color(tint(colors.accent, 0.2))
                .bg(rgb(colors.panel))
                .child(drag::target(
                    div()
                        .id(format!("sidebar-group-header-{group_id}"))
                        .px(p.unit(4.))
                        .min_h(p.unit(26.))
                        .flex()
                        .items_center()
                        .gap(p.unit(8.))
                        .child(handle)
                        .child(name_input)
                        .child(show_name)
                        .when(self.nav_groups.len() > 1, |row| row.child(remove)),
                    Destination::Group(group_index),
                    &view,
                ))
                .when(group.keys.is_empty(), |card| {
                    card.child(
                        div()
                            .h(p.unit(34.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(p.unit(8.))
                            .border(p.unit(1.))
                            .border_color(tint(colors.ink, 0.15))
                            .text_size(p.unit(12.))
                            .text_color(tint(colors.muted, 0.75))
                            .child(crate::tr!("sidebar.empty_group")),
                    )
                })
                .child(rows);
            navigation = navigation.child(drag::target(
                group_card,
                Destination::Navigation(group_id, group.keys.len()),
                &view,
            ));
        }

        let owner = view.clone();
        let add_group = crate::controls::ActionButton::labeled(
            "sidebar-add-group",
            crate::tr!("sidebar.add_group"),
            34.,
        )
        .icon(Icon::Plus)
        .scaled(p.scale)
        .w_full()
        .fill(0.05)
        .on_click(move |_, window, cx| {
            let _ = owner.update(cx, |this, cx| this.add_group(window, cx));
        });

        let my_section = self.playlist_section(false, &p, cx);
        let subscribed_section = self.playlist_section(true, &p, cx);

        let keep_empty = self.keep_empty_divider;
        let owner = view.clone();
        let keep_empty_control = crate::controls::toggle_scaled(
            "sidebar-keep-empty-divider",
            crate::tr!("sidebar.keep_empty_divider"),
            keep_empty,
            p.scale,
            window,
            cx,
        )
        .on_change(move |state, _, _, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.keep_empty_divider = state;
                cx.notify();
            });
        });
        let name_with_divider = self.name_with_divider;
        let owner = view.clone();
        let named_divider_control = crate::controls::toggle_scaled(
            "sidebar-name-with-divider",
            crate::tr!("sidebar.name_with_divider"),
            name_with_divider,
            p.scale,
            window,
            cx,
        )
        .on_change(move |state, _, _, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.name_with_divider = state;
                cx.notify();
            });
        });

        let owner = view.clone();
        let reset = crate::controls::ActionButton::labeled(
            "sidebar-config-reset",
            crate::tr!("assets.reset"),
            36.,
        )
        .fill(0.05)
        .scaled(p.scale)
        .on_click(move |_, window, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.confirm_reset = true;
                window.focus(&this.reset_focus, cx);
                cx.notify();
            });
        });
        let owner = view.clone();
        let cancel = p.cancel(loading).on_click(move |_, window, cx| {
            let _ = owner.update(cx, |this, cx| this.close(false, window, cx));
        });
        let owner = view.clone();
        let confirm = crate::controls::ActionButton::labeled(
            "sidebar-config-confirm",
            crate::tr!("close.confirm"),
            36.,
        )
        .solid(colors.accent, colors.on_accent)
        .scaled(p.scale)
        .disabled(self.loading)
        .on_click(move |_, window, cx| {
            let _ = owner.update(cx, |this, cx| this.close(true, window, cx));
        });
        let error = self.error.as_ref().map(|error| {
            div()
                .text_color(rgb(crate::theme::tokens::ERROR))
                .child(crate::typography::label(error.clone()))
        });
        let owner = view.clone();
        let reset_confirmation = crate::confirmation::Confirmation::new(
            "sidebar-reset-confirmation",
            self.confirm_reset,
            crate::tr!("sidebar.confirm_reset_title"),
            crate::tr!("sidebar.confirm_reset_description"),
            self.reset_focus.clone(),
            move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.confirm_reset = false;
                    if confirmed {
                        this.reset_draft(window, cx);
                    }
                    window.focus(&this.focus, cx);
                    cx.notify();
                });
            },
        )
        .warning()
        .layer(1, true);

        div()
            .absolute()
            .child(
                p.dialog(cx)
                    .focus_handle(self.focus.clone())
                    .layer(0, !self.confirm_reset)
                    .on_ok(move |_, _, _| open && !loading)
                    .on_cancel(move |_, _, _| open && !loading)
                    .request_close(move |confirm, window, cx| {
                        let _ = view.update(cx, |this, cx| this.close(confirm, window, cx));
                    })
                    .popup(
                        p.frame_with_description(
                            crate::tr!("sidebar.customize_sidebar"),
                            Some(crate::tr!("sidebar.customize_hint").into()),
                            460.,
                            loading,
                            window,
                            cx,
                        )
                        .child(
                            div()
                                .relative()
                                .min_h_0()
                                .child(
                                    div()
                                        .id("sidebar-config-scroll")
                                        .pl(p.unit(20.))
                                        .pr(p.unit(26.))
                                        .min_h_0()
                                        .max_h(p.unit(
                                            f32::from(window.viewport_size().height) * 0.85 - 144.,
                                        ))
                                        .overflow_y_scroll()
                                        .track_scroll(&self.scroll)
                                        .flex()
                                        .flex_col()
                                        .gap(p.unit(10.))
                                        .child(section_heading(
                                            crate::tr!("sidebar.navigation"),
                                            colors.muted,
                                            &p,
                                        ))
                                        .child(navigation)
                                        .child(add_group)
                                        .child(option_row(
                                            crate::tr!("sidebar.keep_empty_divider"),
                                            keep_empty_control,
                                            &p,
                                        ))
                                        .child(option_row(
                                            crate::tr!("sidebar.name_with_divider"),
                                            named_divider_control,
                                            &p,
                                        ))
                                        .child(section_heading(
                                            crate::tr!("sidebar.playlist_groups"),
                                            colors.muted,
                                            &p,
                                        ))
                                        .child(my_section)
                                        .child(subscribed_section)
                                        .when(self.loading, |body| {
                                            body.child(crate::typography::label(crate::tr!(
                                                "account.loading"
                                            )))
                                        })
                                        .when_some(error, |body, error| body.child(error)),
                                )
                                .child(crate::controls::scrollbar(
                                    "sidebar-config-scrollbar",
                                    &self.scroll,
                                    colors.ink,
                                )),
                        )
                        .child(p.footer().child(reset).child(cancel).child(confirm)),
                    ),
            )
            .child(reset_confirmation)
            .into_any_element()
    }
}

impl Config {
    fn playlist_section(&self, subscribed: bool, p: &Presentation, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
        let (key, label, expanded) = if subscribed {
            (
                SUBSCRIBED_PLAYLISTS_KEY,
                crate::tr!("playlists.saved_playlists"),
                self.expanded_subscribed,
            )
        } else {
            (
                MY_PLAYLISTS_KEY,
                crate::tr!("playlists.my_playlists"),
                self.expanded_my,
            )
        };
        let hidden = self.hidden_keys.contains(key);
        let owner = view.clone();
        let visibility = crate::controls::ActionButton::new(
            format!("sidebar-playlist-group-visible-{subscribed}"),
            if hidden {
                "sidebar.show_in_sidebar"
            } else {
                "sidebar.hide_from_sidebar"
            },
            if hidden { Icon::EyeOff } else { Icon::Eye },
            26.,
            colors.ink,
        )
        .glyph(15.)
        .scaled(p.scale)
        .fill(0.04)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = owner.update(cx, |this, cx| this.set_group_visibility(key, hidden, cx));
        });
        let owner = view.clone();
        let header = div()
            .id(format!("sidebar-playlist-group-{subscribed}"))
            .min_h(p.unit(26.))
            .px(p.unit(4.))
            .flex()
            .items_center()
            .gap(p.unit(8.))
            .cursor_pointer()
            .child(crate::assets::icon(
                if expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                16. * p.scale,
                colors.muted,
            ))
            .child(
                crate::assets::icon(Icon::ListMusic, 18. * p.scale, colors.ink)
                    .opacity(if hidden { 0.4 } else { 0.8 }),
            )
            .child(
                div()
                    .flex_1()
                    .opacity(if hidden { 0.4 } else { 1. })
                    .child(label),
            )
            .child(visibility)
            .on_click(move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if subscribed {
                        this.expanded_subscribed = !this.expanded_subscribed;
                    } else {
                        this.expanded_my = !this.expanded_my;
                    }
                    cx.notify();
                });
            });
        let mut card = div()
            .flex()
            .flex_col()
            .gap(p.unit(6.))
            .p(p.unit(8.))
            .rounded(p.unit(8.))
            .border(p.unit(1.))
            .border_color(tint(colors.accent, 0.2))
            .bg(rgb(colors.panel))
            .child(header);
        if expanded {
            if !subscribed {
                let options = [
                    crate::tr!("playlist_picker.local_playlists"),
                    crate::tr!("playlist_picker.online_playlists"),
                ];
                let owner = view.clone();
                card = card.child(
                    crate::select_field::SelectField::new(
                        "sidebar-playlist-source",
                        crate::tr!("playlists.playlist_source"),
                        &options,
                        usize::from(self.edit_online_playlists),
                    )
                    .inline(label)
                    .scaled(p.scale)
                    .on_change(move |index, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.edit_online_playlists = index == 1;
                            cx.notify();
                        });
                    }),
                );
            }
            let kind = if subscribed {
                PlaylistKind::Subscribed
            } else if self.edit_online_playlists {
                PlaylistKind::Online
            } else {
                PlaylistKind::Local
            };
            let entries = self.playlist_rows(kind);
            card = card.child(playlist_rows(
                &entries,
                kind,
                &view,
                &self.hidden_keys,
                colors.ink,
                colors.muted,
                p,
            ));
            if entries.is_empty() && !self.loading {
                card = card.child(empty_playlist_list(colors.muted, p));
            }
        }
        card
    }
}

fn section_heading(label: &'static str, color: u32, p: &Presentation) -> Div {
    div()
        .px(p.unit(4.))
        .text_size(p.unit(12.))
        .line_height(p.unit(16.))
        .text_color(tint(color, 0.8))
        .child(crate::typography::label(label))
}

fn option_row(label: &'static str, control: impl IntoElement, p: &Presentation) -> Div {
    div()
        .px(p.unit(4.))
        .flex()
        .items_center()
        .justify_between()
        .child(crate::typography::label(label))
        .child(control)
}

fn empty_playlist_list(color: u32, p: &Presentation) -> Div {
    div()
        .h(p.unit(34.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(p.unit(12.))
        .text_color(tint(color, 0.75))
        .child(crate::tr!("sidebar.no_playlists"))
}

fn playlist_rows(
    entries: &[PlaylistEntry],
    kind: PlaylistKind,
    owner: &WeakEntity<Config>,
    hidden_keys: &BTreeSet<String>,
    ink: u32,
    muted: u32,
    p: &Presentation,
) -> Div {
    let mut rows = div().flex().flex_col().gap(p.unit(6.));
    for (index, entry) in entries.iter().enumerate() {
        let hidden = hidden_keys.contains(&entry.key);
        let handle = drag::handle(
            format!("sidebar-playlist-drag-{:?}-{}", kind, entry.key).into(),
            Item::Playlist(kind, entry.key.clone()),
            entry.label.clone(),
            owner,
            muted,
            p.scale,
        );
        let visibility_owner = owner.clone();
        let key = entry.key.clone();
        let visibility = crate::controls::ActionButton::new(
            gpui_kit::ElementId::Name(
                format!("sidebar-playlist-visibility-{kind:?}-{index}").into(),
            ),
            if hidden {
                "sidebar.show_in_sidebar"
            } else {
                "sidebar.hide_from_sidebar"
            },
            if hidden { Icon::EyeOff } else { Icon::Eye },
            26.,
            ink,
        )
        .glyph(14.)
        .scaled(p.scale)
        .fill(if hidden { 0.08 } else { 0.04 })
        .on_click(move |_, _, cx| {
            let _ =
                visibility_owner.update(cx, |this, cx| this.toggle_playlist_visibility(&key, cx));
        });
        rows = rows.child(drag::target(
            div()
                .id(gpui_kit::ElementId::Name(
                    format!("sidebar-playlist-row-{kind:?}-{index}").into(),
                ))
                .min_h(p.unit(38.))
                .px(p.unit(8.))
                .rounded(p.unit(8.))
                .flex()
                .items_center()
                .gap(p.unit(12.))
                .bg(tint(ink, 0.035))
                .child(handle)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .opacity(if hidden { 0.45 } else { 1. })
                        .child(crate::typography::label(entry.label.clone())),
                )
                .child(visibility),
            Destination::Playlist(kind, index),
            owner,
        ));
    }
    rows
}
