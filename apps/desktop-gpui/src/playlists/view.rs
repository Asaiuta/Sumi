use super::*;
use crate::assets::Icon;
use crate::menu::ContextMenuExt;
use crate::{
    controls::{ActionButton, standard, tint},
    navigation::{PlaylistKey, Route, SidebarSelection},
};
use gpui_kit::{
    base::{Button, Placement, motion},
    prelude::FluentBuilder,
};

impl PlaylistSidebar {
    pub fn sidebar_sizes(&mut self, expansion: f32, cx: &App) -> std::rc::Rc<Vec<Size<Pixels>>> {
        let preferences = cx.global::<crate::preferences::Preferences>();
        self.layout.sync(
            &self.groups,
            layout::LayoutInputs {
                online: self.online,
                error: self.error.is_some(),
                expansion,
                covers: preferences.sidebar_playlist_cover,
                sources: preferences.media_sources_enabled,
                downloads: crate::downloads::enabled(cx),
            },
            &preferences.sidebar,
        );
        self.layout.sizes.clone()
    }
    pub fn sidebar_row(
        &self,
        index: usize,
        selection: Option<&SidebarSelection>,
        expanded: f32,
        config: Entity<crate::sidebar_config::Config>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use super::layout::Row;
        match self.layout.rows[index] {
            Row::Navigation => div().into_any_element(),
            Row::Heading => self.heading(expanded, cx).into_any_element(),
            Row::Owned(i) => self.row(
                &self.groups.owned[i],
                selection,
                expanded,
                config,
                window,
                cx,
            ),
            Row::Saved(i) => self.row(
                &self.groups.saved[i],
                selection,
                expanded,
                config,
                window,
                cx,
            ),
            Row::SavedHeading => self.saved_heading(expanded, cx).into_any_element(),
            Row::Retry => ActionButton::labeled(
                "playlist-retry",
                crate::tr!("cloud.could_not_load_click_to_retry"),
                32.,
            )
            .icon(Icon::Refresh)
            .mx(px(12.))
            .disabled(self.task.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            .into_any_element(),
            Row::Footer => div().h(px(12.)).into_any_element(),
        }
    }
    fn heading(&self, expanded: f32, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
        let online = self.online;
        div()
            .w_full()
            .h(px(48. * expanded))
            .overflow_hidden()
            .flex_shrink_0()
            .opacity(expanded)
            .pl(px(24.))
            .pr(px(22.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                crate::select_field::SelectField::new(
                    "playlist-source",
                    crate::tr!("playlists.playlist_source"),
                    &[
                        crate::tr!("playlist_picker.local_playlists"),
                        crate::tr!("playlist_picker.online_playlists"),
                    ],
                    usize::from(online),
                )
                .inline(crate::tr!("playlists.my_playlists"))
                .on_change(move |index, _, cx| {
                    let _ = view.update(cx, |this, cx| this.source(index == 1, cx));
                }),
            )
            .child(
                ActionButton::new(
                    "sidebar-create",
                    "assets.create_playlist",
                    Icon::Plus,
                    26.,
                    colors.ink,
                )
                .w(px(31.2))
                .glyph(13.)
                .fill(0.05)
                .hover_fill(0.1)
                .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
            )
    }
    fn saved_heading(&self, expanded: f32, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .mx(px(12. + 4. * expanded))
                    .my(px(4.))
                    .h(px(1.))
                    .bg(rgb(colors.border)),
            )
            .child(
                div()
                    .h(px(44. * expanded))
                    .overflow_hidden()
                    .opacity(expanded)
                    .pl(px(24.))
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .text_color(tint(colors.muted, 0.7))
                    .child(crate::tr!("playlists.saved_playlists")),
            )
    }
    fn row(
        &self,
        playlist: &data::Playlist,
        selection: Option<&SidebarSelection>,
        expanded: f32,
        config: Entity<crate::sidebar_config::Config>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, route) = if self.online {
            let id = playlist
                .playlist_id
                .parse()
                .expect("normalized provider playlist identity");
            (
                PlaylistKey::Online(id),
                Route::ncm_collection(crate::online::data::DetailRoute::new(
                    crate::online::data::CollectionKind::Playlist,
                    id,
                )),
            )
        } else {
            (
                PlaylistKey::Local(playlist.playlist_id.clone()),
                Route::Playlist(playlist.playlist_id.clone()),
            )
        };
        let selected = selection == Some(&SidebarSelection::Playlist(key.clone()));
        let show_cover = cx
            .global::<crate::preferences::Preferences>()
            .sidebar_playlist_cover;
        let id = ElementId::Name(
            format!("sidebar-playlist-{}-{}", self.online, playlist.playlist_id).into(),
        );
        let hover = window.use_keyed_state((id.clone(), "hover"), cx, |_, _| false);
        let colors = crate::theme::colors(cx);
        let alpha = motion::transition(
            (id.clone(), "fill"),
            if selected {
                0.1
            } else if *hover.read(cx) {
                0.05
            } else {
                0.
            },
            standard(250),
            window,
            cx,
        );
        let cover = show_cover
            .then(|| {
                playlist
                    .cover_media_id
                    .as_ref()
                    .or(playlist.cover_url.as_ref())
                    .and_then(|id| self.client.covers.get(id, 28. + expanded * 8., window))
            })
            .flatten();
        let row = Button::new(id.clone())
            .accessibility_label(playlist.name.clone())
            .h(px(if show_cover { 52. } else { 42. }))
            .flex_shrink_0()
            .px(px(if show_cover { 10. + 2. * expanded } else { 12. }))
            .rounded(px(8.))
            .overflow_hidden()
            .relative()
            .flex()
            .items_center()
            .justify_start()
            .gap(px(12. * expanded))
            .cursor_pointer()
            .bg(tint(
                if selected { colors.accent } else { colors.ink },
                alpha,
            ))
            .text_size(px(14.))
            .text_color(tint(
                if selected { colors.accent } else { colors.ink },
                if selected { 1. } else { 0.8 },
            ))
            .when(selected, |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(8.))
                        .bottom(px(8.))
                        .w(px(3.))
                        .rounded_full()
                        .bg(rgb(colors.accent)),
                )
            })
            .when(show_cover, |el| {
                el.child(crate::cover_image::zoomed(
                    cover,
                    false,
                    28. + 8. * expanded,
                    6.,
                    1.,
                ))
            })
            .when(!show_cover, |el| {
                el.child(
                    crate::assets::icon(
                        Icon::ListMusic,
                        22. - 2. * expanded,
                        if selected { colors.accent } else { colors.ink },
                    )
                    .opacity(if selected { 1. } else { 0.8 }),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .opacity(expanded)
                    .child(crate::typography::label(playlist.name.clone())),
            )
            .on_hover(move |value, _, cx| {
                hover.update(cx, |state, cx| {
                    *state = *value;
                    cx.notify();
                })
            })
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Navigate(route.clone()))));
        let menu_key = key.route_key();
        let config = config.downgrade();
        let row = row.context_menu(move |menu, _, _| {
            crate::sidebar_config::menu(menu, config.clone(), Some(menu_key.clone()))
        });
        // The virtual list lays this row out as a separate root. Its width
        // must come from the sidebar before the button can truncate the name.
        let region = div()
            .id((id.clone(), "hint-region"))
            .w_full()
            .pl(px(8. + 4. * expanded))
            .pr(px(8. + 10. * expanded))
            .pb(px(4.))
            .flex()
            .flex_col()
            .child(row);
        if expanded < 0.5 {
            crate::tooltip::hint(
                (id, "hint"),
                region,
                playlist.name.clone(),
                Placement::Right,
                window,
                cx,
            )
            .into_any_element()
        } else {
            region.into_any_element()
        }
    }
}
