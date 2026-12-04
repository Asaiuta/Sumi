use super::full::SeekRail;
use super::*;
use crate::assets::Icon;

impl PlayerView {
    fn bar_track_info(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let edge = if compact { 40. } else { 56. };
        div()
            .h(px(edge))
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(if compact { 8. } else { 12. }))
            .child(
                div()
                    .id("open-player")
                    .size(px(edge))
                    .flex_shrink_0()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .child(self.artwork(edge, 8., cx))
                    .hover(|el| el.opacity(0.8))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.mode(true, window, cx);
                        window.focus(&this.focus, cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(if compact { 2. } else { 4. }))
                    .child(
                        self.heading.clone().cached(
                            StyleRefinement::default().w_full().h(px(if compact {
                                17.5
                            } else {
                                24.
                            })),
                        ),
                    )
                    .child(self.subtitle.clone()),
            )
            .child(
                self.track_menu_button(
                    circle(
                        "bar-more",
                        "assets.more_77",
                        Icon::MoreHorizontal,
                        if compact { 24. } else { 28. },
                        crate::theme::colors(cx).muted,
                    )
                    .glyph(if compact { 15. } else { 18. }),
                    compact,
                    cx,
                )
                .anchor(Anchor::BottomLeft),
            )
    }

    pub(super) fn track_menu_button(
        &self,
        button: crate::controls::ActionButton,
        show_quality: bool,
        cx: &mut Context<Self>,
    ) -> crate::menu::MenuTrigger {
        let owner = cx.entity().downgrade();
        let local_path = self
            .snapshot
            .playback
            .file_path
            .clone()
            .filter(|path| !path.starts_with("http://") && !path.starts_with("https://"));
        let track_id = self.snapshot.playback.track_id;
        let copy_source = match (track_id, local_path.as_deref()) {
            (Some(track), _) if crate::downloads::has_completed_download(track, cx) => {
                Some(crate::file_clipboard::Source::Downloaded(track))
            }
            (None, Some(path)) => Some(crate::file_clipboard::Source::Local(
                std::path::PathBuf::from(path),
            )),
            _ => None,
        };
        let context = super::track_menu::Context {
            title: self.snapshot.playback.title.clone(),
            track_id,
            can_add: super::full::playlist_target(&self.snapshot.playback).is_some(),
            player_actions: true,
            local_actions: true,
            local_path,
            copy_source,
            media_id: self
                .snapshot
                .playback
                .track_id
                .is_none()
                .then(|| self.snapshot.playback.media_id.clone())
                .flatten(),
            copy_label: crate::tr!("list_actions.copy_title"),
        };
        let services = self.client.services.clone();
        let apple = !show_quality
            && self.full
            && cx.global::<crate::preferences::Preferences>().player_layout == PlayerLayout::Apple;
        let ink = self.ink;
        let fm_options = self.snapshot.playback.fm.clone();
        let download_track = crate::downloads::playback_track(&self.snapshot.playback);
        button.dropdown_menu(move |mut menu, _, cx| {
            if crate::downloads::enabled(cx)
                && let Some(track) = &download_track
            {
                menu = menu.item(
                    crate::menu::MenuItem::new(crate::tr!("assets.download_song"))
                        .submenu(crate::downloads::quality_menu(track.clone())),
                );
            }
            if apple {
                let mut tools = Self::utility_menu(crate::menu::Menu::default().cover(ink), &owner)
                    .item(
                        MenuItem::new(crate::tr!("assets.desktop_lyric"))
                            .icon(Icon::Captions)
                            .on_click(|_, _, cx| crate::desktop_lyrics::toggle(cx)),
                    );
                if let Some(options) = fm_options.clone() {
                    let owner = owner.clone();
                    tools = tools.item(
                        MenuItem::new(crate::tr!("assets.fm_mode_scene"))
                            .icon(Icon::Radio)
                            .on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.toolbox.open(
                                        toolbox::Tool::Fm(options.clone()),
                                        window,
                                        cx,
                                    )
                                });
                            }),
                    );
                }
                menu = menu
                    .cover(ink)
                    .item(MenuItem::new(crate::tr!("assets.more_controls")).submenu(tools));
            }
            if show_quality
                && cx
                    .global::<crate::preferences::Preferences>()
                    .show_bar_quality_switch
            {
                menu = menu.item(
                    crate::menu::MenuItem::new(crate::tr!("settings.online_audio_quality"))
                        .submenu(crate::settings::playback_quality_menu(services.clone())),
                );
            }
            let owner = owner.clone();
            let path = context.local_path.clone();
            let copy_source = context.copy_source.clone();
            let delete_media_id = context.media_id.clone();
            let delete_title = context.title.clone();
            let copy_title = context.title.clone();
            let track_id = context.track_id;
            let services = services.clone();
            super::track_menu::build(
                menu.min_w(px(220.)).label(context.title.clone()),
                context.clone(),
                move |action, window, cx| {
                    let _ = owner.update(cx, |this, cx| match action {
                        super::track_menu::Action::AddToPlaylist => {
                            if let Some(target) =
                                super::full::playlist_target(&this.snapshot.playback)
                            {
                                this.dismiss_toolbox(window, cx);
                                let user = this.client.online_likes.snapshot().user;
                                this.add_to_playlist(vec![target], user, window, cx);
                            }
                        }
                        super::track_menu::Action::Comments => {
                            this.open_comments(window, cx);
                        }
                        super::track_menu::Action::CopyFile => {
                            if let Some(source) = copy_source.clone() {
                                crate::file_clipboard::copy(source, services.clone(), cx);
                            }
                        }
                        super::track_menu::Action::CopyTitle
                        | super::track_menu::Action::CopyId
                        | super::track_menu::Action::Share => {
                            if let Some(value) =
                                super::track_menu::clipboard_value(action, &copy_title, track_id)
                            {
                                cx.write_to_clipboard(ClipboardItem::new_string(value));
                            }
                        }
                        super::track_menu::Action::SearchSame => {
                            if let Some(action) = super::track_menu::player_action(
                                super::track_menu::Action::SearchSame,
                                this.snapshot.playback.title.clone(),
                                this.snapshot.playback.artist.clone(),
                                this.snapshot.playback.track_id,
                            ) {
                                cx.defer(move |cx| crate::actions::dispatch(action, cx));
                            }
                        }
                        super::track_menu::Action::OpenLocation => {
                            if let Some(path) = &path {
                                cx.reveal_path(std::path::Path::new(path));
                            }
                        }
                        super::track_menu::Action::CopyPath => {
                            if let Some(path) = &path {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                            }
                        }
                        super::track_menu::Action::DeleteFile => {
                            this.confirm_delete_file(
                                delete_media_id.clone(),
                                path.clone(),
                                delete_title.clone(),
                                window,
                                cx,
                            );
                        }
                    });
                },
            )
        })
    }

    pub(super) fn bar(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let bar = div()
            .font(app_font(cx))
            .relative()
            .w_full()
            .h(px(80.))
            .flex_shrink_0()
            .bg(rgb(crate::theme::colors(cx).panel))
            .border_t_1()
            .border_color(tint(crate::theme::colors(cx).accent, 0.1));
        if compact_layout(width) {
            // 32px outer padding, 176px transport, 172px tools, two 16px gaps.
            let progress_width = (width - 412.).max(1.);
            bar.child(
                div()
                    .h_full()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(self.transport(TransportLayout::Compact, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .pt(px(8.))
                            .pb(px(4.))
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(self.bar_track_info(true, cx).flex_1())
                                    .child(self.time_bar.clone()),
                            )
                            .child(self.seek_bar(
                                &self.bar_slider,
                                SeekRail {
                                    width: progress_width,
                                    height: 10.,
                                    rail: 3.,
                                    thumb: 10.,
                                    ink: crate::theme::colors(cx).accent,
                                },
                                window,
                                cx,
                            )),
                    )
                    .child(self.utility(false, cx).flex_shrink_0()),
            )
        } else {
            bar.child(
                self.bar_track_info(false, cx)
                    .absolute()
                    .left(px(12.))
                    .top(px(12.))
                    .w(px((width - 364.) / 2.)),
            )
            .child(
                div()
                    .absolute()
                    .left(px((width - 244.) / 2.))
                    .top(px(17.))
                    .child(self.transport(TransportLayout::Bar, cx)),
            )
            .child(
                div()
                    .absolute()
                    .right(px(12.))
                    .top(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(
                        cx.global::<crate::preferences::Preferences>()
                            .show_bar_quality_switch,
                        |el| {
                            let app = self.client.services.clone();
                            el.child(
                                crate::theme::circle(
                                    "bar-quality",
                                    "settings.online_audio_quality",
                                    Icon::AudioWaveform,
                                    28.,
                                    crate::theme::colors(cx).muted,
                                )
                                .dropdown_menu(move |_, _, _| {
                                    crate::settings::playback_quality_menu(app.clone())
                                })
                                .anchor(Anchor::BottomRight),
                            )
                        },
                    )
                    .child(self.time_bar.clone())
                    .child(self.utility(false, cx)),
            )
            .child(
                self.seek_bar(
                    &self.bar_slider,
                    SeekRail {
                        width,
                        height: 16.,
                        rail: 3.,
                        thumb: 12.,
                        ink: crate::theme::colors(cx).accent,
                    },
                    window,
                    cx,
                )
                .absolute()
                .top(px(-8.))
                .left_0(),
            )
        }
    }
}
