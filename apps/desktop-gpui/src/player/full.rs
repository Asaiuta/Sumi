use super::*;
use crate::assets::Icon;
use crate::theme::tokens;

mod apple;
mod layout;
pub(super) use layout::AppleColumn;
use layout::{Cover, FullLayout, LyricVisibility};

impl PlayerView {
    pub(super) fn full_player(
        &self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let preferences = cx.global::<crate::preferences::Preferences>();
        let mode = preferences.player_layout;
        let fullscreen_cover = mode == PlayerLayout::FullCover;
        let show_playback_source = preferences.show_playback_source;
        let blur = preferences.player_background == crate::preferences::PlayerBackground::Blur;
        let layout = FullLayout::new(
            mode,
            width,
            height,
            preferences.cover_ratio,
            LyricVisibility {
                hidden: self.pure,
                available: !self.snapshot.lyrics.lines.is_empty(),
                auto_center: preferences.auto_center_cover,
                queue_open: self.queue,
            },
        );
        let lyric_bottom = if mode == PlayerLayout::Apple {
            64.
        } else {
            80.
        };
        let lyric_font = preferences.lyrics.sizes(height).0;
        let ink = self.ink;
        let lyric_alpha = motion::transition(
            "lyrics-visible",
            if layout.centered || self.queue {
                0.
            } else {
                1.
            },
            crate::controls::standard(600),
            window,
            cx,
        );

        let controls_alpha = motion::transition(
            "immersive-controls",
            if self.immersive.read(cx).active() {
                0.
            } else {
                1.
            },
            crate::controls::standard(400),
            window,
            cx,
        );
        let images = self.images.read(cx).frame(cx.reduce_motion());
        let scene_alpha = images.scene_alpha;
        if scene_alpha < 1. {
            window.request_animation_frame();
        }
        let cover = layout.cover.map(|mut cover| {
            cover.center_x = motion::transition(
                "cover-center",
                cover.center_x,
                crate::controls::standard(600),
                window,
                cx,
            );
            cover
        });
        let painted_cover = cover.map(|mut cover| {
            if mode != PlayerLayout::Classic {
                return cover;
            }
            let scale = motion::transition(
                "cover-play-scale",
                if self.snapshot.playback.playing {
                    1.
                } else {
                    0.9
                },
                spring_cover(),
                window,
                cx,
            );
            cover.edge *= scale;
            cover.radius *= scale;
            cover
        });
        let info_style = TrackInfoStyle::new(height, window, cx);
        let lyric_top = match mode {
            PlayerLayout::FullCover | PlayerLayout::FullLyric => {
                64. + info_style.height(!self.snapshot.playback.album.is_empty()) + 24.
            }
            _ => 56.,
        };
        let info = match mode {
            PlayerLayout::Classic => cover.map(|cover| InfoPlacement {
                x: cover.center_x - cover.edge / 2. + 8.,
                y: cover.center_y + cover.edge / 2. + 24.,
                width: cover.edge - 16.,
                alpha: 1.,
            }),
            PlayerLayout::FullLyric => Some(InfoPlacement {
                x: 80.,
                y: 64.,
                width: width - 160.,
                alpha: lyric_alpha,
            }),
            PlayerLayout::FullCover => Some(InfoPlacement {
                x: layout.lyric_left + lyric_font,
                y: 64.,
                width: width - layout.lyric_left - 80. - lyric_font,
                alpha: lyric_alpha,
            }),
            PlayerLayout::Apple => None,
        };
        let solid = motion::transition(
            "solid-background",
            crate::controls::RgbTransition(rgb(images
                .color
                .unwrap_or(tokens::player::FALLBACK_BACKGROUND))),
            ease(500),
            window,
            cx,
        );
        self.full_visuals.update(cx, |view, cx| {
            view.configure(
                VisualFrame {
                    key: VisualKey {
                        width,
                        height,
                        cover: painted_cover,
                        info,
                        info_style,
                        scene_alpha,
                        controls_alpha,
                        solid: solid.0,
                        blur,
                        mode,
                        ink,
                        source: show_playback_source.then_some(
                            if self.snapshot.playback.track_id.is_some() {
                                "ONLINE"
                            } else {
                                "LOCAL"
                            },
                        ),
                        title: self.snapshot.playback.title.clone(),
                        artist: self.snapshot.playback.artist.clone(),
                        album: self.snapshot.playback.album.clone(),
                        quality: self.full_quality(),
                        lyric_format: self.snapshot.lyrics.format,
                    },
                    #[cfg(windows)]
                    motion_cover: self.motion_cover.clone(),
                    images: images.images,
                },
                cx,
            )
        });
        let mut view = div()
            .id("full-player-surface")
            .font(app_font(cx))
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(solid.0)
            .text_color(rgb(ink))
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if *hovered {
                    this.reset_immersive(cx);
                } else {
                    this.full_hovered = false;
                    this.immersive.update(cx, |mode, cx| mode.player_leave(cx));
                }
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let hovered = (mode == PlayerLayout::FullLyric
                    || event.position.x >= px(layout.lyric_left))
                    && event.position.y >= px(56.)
                    && event.position.y < px(height - lyric_bottom);
                if this.full_hovered != hovered {
                    this.full_hovered = hovered;
                    cx.notify();
                }
                this.reset_immersive(cx);
            }))
            .child(
                self.full_visuals
                    .clone()
                    .cached(StyleRefinement::default().absolute().size_full()),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .w_full()
                    .h(px(80.))
                    .child(self.spectrum.clone()),
            )
            .child(
                self.immersive_controls(
                    crate::window_chrome::drag_region()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(56.)),
                    "immersive-top-drag-region",
                    cx,
                ),
            )
            .when(mode == PlayerLayout::Classic || fullscreen_cover, |el| {
                el.child(
                    self.immersive_controls(
                        div()
                            .absolute()
                            .left(px(12.))
                            .top(px(8.))
                            .occlude()
                            .opacity(controls_alpha)
                            .when(controls_alpha < 0.001, |el| el.invisible())
                            .child(self.lyric_toggle(mode, cx)),
                        "immersive-top-left",
                        cx,
                    ),
                )
            })
            .when(mode == PlayerLayout::Apple, |el| {
                el.child(
                    self.collapse_handle(width, cx)
                        .opacity(controls_alpha)
                        .when(controls_alpha < 0.001, |el| el.invisible())
                        .on_hover(cx.listener(|this, hovered, _, cx| {
                            this.immersive
                                .update(cx, |mode, cx| mode.controls_hover(*hovered, cx));
                        })),
                )
            })
            .child(
                self.immersive_controls(
                    div()
                        .absolute()
                        .right(px(12.))
                        .top(px(8.))
                        .occlude()
                        .opacity(controls_alpha)
                        .when(controls_alpha < 0.001, |el| el.invisible())
                        .flex()
                        .gap(px(12.))
                        .child(
                            circle(
                                "full-layout",
                                "settings.player_layout",
                                Icon::LayoutTemplate,
                                40.,
                                ink,
                            )
                            .glyph(20.)
                            .dropdown_menu(move |menu, _, _| {
                                PlayerLayout::ALL.into_iter().fold(
                                    menu.cover(ink),
                                    |menu, choice| {
                                        let item = MenuItem::new(choice.label());
                                        let item = if choice == mode {
                                            item.icon(Icon::Check)
                                        } else {
                                            item
                                        };
                                        menu.item(item.on_click(move |_, _, cx| {
                                            crate::preferences::change(cx, |p| {
                                                p.player_layout = choice
                                            })
                                        }))
                                    },
                                )
                            }),
                        )
                        .child(
                            circle(
                                "full-fullscreen",
                                "assets.enter_full_screen",
                                Icon::Maximize,
                                40.,
                                ink,
                            )
                            .glyph(20.)
                            .hover_fill(0.1)
                            .on_click(|_, window, _| window.toggle_fullscreen()),
                        )
                        .child(
                            circle("full-minimize", "assets.minimize", Icon::Minus, 40., ink)
                                .glyph(16.)
                                .on_click(|_, window, _| window.minimize_window()),
                        )
                        .child(
                            circle("full-maximize", "assets.maximize", Icon::Square, 40., ink)
                                .glyph(16.)
                                .on_click(|_, window, _| {
                                    crate::window_chrome::toggle_maximize(window);
                                }),
                        )
                        .child(
                            circle("full-close", "account.close", Icon::Close, 40., ink)
                                .glyph(20.)
                                .on_click(|_, _, cx| {
                                    cx.defer(|cx| {
                                        crate::actions::dispatch(
                                            crate::actions::Action::RequestClose,
                                            cx,
                                        )
                                    });
                                }),
                        ),
                    "immersive-top-right",
                    cx,
                ),
            );
        if lyric_alpha > 0. {
            view = view.child(
                self.lyric_panel(
                    layout.lyric_left,
                    width,
                    height,
                    lyric_top,
                    lyric_bottom,
                    cx,
                )
                .opacity(lyric_alpha),
            );
        } else {
            self.lyric_view.update(cx, |view, _| view.deactivate());
        }
        if !layout.centered && !self.queue {
            view = view.child(self.lyric_actions(height, window, cx));
        }
        let controls = if let Some((column, cover)) = layout.apple.zip(cover) {
            self.apple_controls(column, cover, window, cx)
                .into_any_element()
        } else {
            self.immersive_controls(
                self.bottom_bar(&layout, window, cx),
                "immersive-bottom-bar",
                cx,
            )
            .into_any_element()
        };
        view.child(
            div()
                .absolute()
                .inset_0()
                .opacity(controls_alpha)
                .when(controls_alpha < 0.001, |el| el.invisible())
                .child(controls),
        )
    }

    fn immersive_controls(
        &self,
        controls: Div,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        controls
            .id(id)
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.immersive
                    .update(cx, |mode, cx| mode.controls_hover(*hovered, cx));
            }))
    }

    fn lyric_toggle(
        &self,
        mode: PlayerLayout,
        cx: &mut Context<Self>,
    ) -> crate::controls::ActionButton {
        let apple = mode == PlayerLayout::Apple;
        let visible = !self.pure && !self.queue && !self.snapshot.lyrics.lines.is_empty();
        circle(
            "lyric-toggle",
            if self.pure || self.queue {
                "player.show_lyrics"
            } else {
                "player.center_cover"
            },
            if apple {
                if visible {
                    Icon::AmLyricsActive
                } else {
                    Icon::AmLyrics
                }
            } else {
                Icon::TextQuote
            },
            if apple { 36. } else { 40. },
            self.ink,
        )
        .glyph(if apple { 36. } else { 20. })
        .content_opacity(if apple { 0.45 } else { 1. })
        .hover_fill(0.1)
        .disabled(mode == PlayerLayout::FullCover || self.snapshot.lyrics.lines.is_empty())
        .opacity(if !apple && (self.pure || self.queue) {
            0.4
        } else {
            1.
        })
        .on_click(cx.listener(|this, _, window, cx| {
            this.pure = !this.queue && !this.pure;
            this.set_queue(false, window, cx);
        }))
    }
    fn full_quality(&self) -> Option<&'static str> {
        super::known_quality(&self.snapshot)
            .map(|quality| if quality == "SQ" { "Lossless" } else { quality })
    }

    fn bottom_bar(&self, layout: &FullLayout, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let ink = self.ink;
        let progress_width = ((layout.width - 32.) * 0.35).clamp(360., 480.) - 88.;
        let left = (layout.width - progress_width) / 2.;
        let tag_height = if self.snapshot.playback.ab_loop.enabled {
            20.
        } else {
            0.
        };
        let add_target = playlist_target(&self.snapshot.playback);
        div()
            .absolute()
            .left_0()
            .bottom_0()
            .w_full()
            .h(px(80. + tag_height))
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .top(px(20.))
                    .flex()
                    .gap(px(8.))
                    .child(
                        circle(
                            "close-player",
                            "assets.close_full_player",
                            Icon::ChevronDown,
                            40.,
                            ink,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.mode(false, window, cx))),
                    )
                    .child(crate::likes::for_track(
                        "full-like",
                        &self.client,
                        crate::likes::playback_id(&self.snapshot.playback),
                        40.,
                        20.,
                        ink,
                    ))
                    .child(
                        circle(
                            "full-comment",
                            "assets.comments",
                            Icon::MessageCircle,
                            40.,
                            ink,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_comments(window, cx)),
                        ),
                    )
                    .when(crate::downloads::enabled(cx), |el| {
                        el.when_some(
                            crate::downloads::playback_track(&self.snapshot.playback),
                            |el, track| {
                                el.child(
                                    circle(
                                        "full-download",
                                        "assets.download_song",
                                        Icon::Download,
                                        40.,
                                        ink,
                                    )
                                    .dropdown_menu(
                                        move |menu, _, cx| {
                                            if crate::downloads::enabled(cx) {
                                                crate::downloads::quality_menu(track.clone())
                                            } else {
                                                menu
                                            }
                                        },
                                    ),
                                )
                            },
                        )
                    })
                    .when_some(add_target, |el, target| {
                        el.child(
                            circle(
                                "full-add",
                                "assets.add_to_playlist",
                                Icon::ListPlus,
                                40.,
                                ink,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.dismiss_toolbox(window, cx);
                                    let user = this.client.online_likes.snapshot().user;
                                    this.add_to_playlist(vec![target.clone()], user, window, cx);
                                },
                            )),
                        )
                    }),
            )
            .child(
                div()
                    .absolute()
                    .left(px((layout.width - 232.) / 2.))
                    .top(px(8.))
                    .child(self.transport(TransportLayout::Full, cx)),
            )
            .child(
                div()
                    .absolute()
                    .right(px(16.))
                    .top(px(20.))
                    .child(self.utility(true, cx)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(left - 44.))
                    .bottom(px(8. + tag_height))
                    .w(px(progress_width + 88.))
                    .h(px(20.))
                    .child(self.time_full.clone()),
            )
            .child(
                self.seek_bar(
                    &self.full_slider,
                    SeekRail {
                        width: progress_width,
                        height: 20.,
                        rail: 4.,
                        thumb: 14.,
                        ink,
                    },
                    window,
                    cx,
                )
                .absolute()
                .left(px(left))
                .bottom(px(8. + tag_height)),
            )
    }
    pub(super) fn seek_bar(
        &self,
        slider: &Entity<crate::value_slider::ValueSlider>,
        rail: SeekRail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let offset = cx
            .global::<crate::preferences::Preferences>()
            .lyric_offsets
            .get(&self.snapshot.playback);
        slider.update(cx, |slider, cx| {
            slider.set_lyrics(self.snapshot.lyrics.lines.clone(), offset);
            slider.configure(
                None,
                self.snapshot.playback.duration,
                crate::value_slider::SliderStyle {
                    ink: rail.ink,
                    track: tint(
                        if self.full {
                            rail.ink
                        } else {
                            crate::theme::colors(cx).ink
                        },
                        if self.full { 0.25 } else { 0.12 },
                    ),
                    height: rail.height,
                    rail: rail.rail,
                    thumb: rail.thumb,
                    vertical: false,
                },
                window,
                cx,
            )
        });
        div()
            .w(px(rail.width))
            .h(px(rail.height))
            .child(slider.clone())
    }
}

pub(super) fn playlist_target(playback: &Playback) -> Option<crate::selection::TrackRef> {
    let target = crate::likes::playback_id(playback)?;
    target.supports_playlist_addition().then_some(target)
}

/// Snap shared gradient boundaries in device pixels so adjacent segments cannot
/// leave a fractional-pixel seam at 100%, 125% or 200% scale.
fn edge_shade(top: bool) -> Div {
    let height = if top { 80. } else { 192. };
    div()
        .absolute()
        .left_0()
        .w_full()
        .h(px(height))
        .when(top, |el| el.top_0())
        .when(!top, |el| el.bottom_0())
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let stops = [
                        (0., 0.5),
                        (0.12, 0.44),
                        (0.25, 0.36),
                        (0.4, 0.27),
                        (0.55, 0.18),
                        (0.7, 0.1),
                        (0.85, 0.04),
                        (1., 0.),
                    ];
                    let scale = window.scale_factor();
                    let edge = |fraction: f32| {
                        let y = f32::from(bounds.top()) + f32::from(bounds.size.height) * fraction;
                        px((y * scale).round() / scale)
                    };
                    for pair in stops.windows(2) {
                        let (start, end, alpha_start, alpha_end) = if top {
                            (pair[0].0, pair[1].0, pair[0].1, pair[1].1)
                        } else {
                            (1. - pair[1].0, 1. - pair[0].0, pair[1].1, pair[0].1)
                        };
                        let y = edge(start);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.left(), y),
                                size(bounds.size.width, edge(end) - y),
                            ),
                            linear_gradient(
                                180.,
                                linear_color_stop(tint(tokens::BLACK, alpha_start), 0.),
                                linear_color_stop(tint(tokens::BLACK, alpha_end), 1.),
                            ),
                        ));
                    }
                },
            )
            .size_full(),
        )
}

pub(super) struct SeekRail {
    pub width: f32,
    pub height: f32,
    pub rail: f32,
    pub thumb: f32,
    pub ink: u32,
}

// Static artwork/text are siblings of timed lyrics and controls, so a lyric
// animation cannot invalidate their cached GPUI subtree.
#[derive(PartialEq)]
struct InfoPlacement {
    x: f32,
    y: f32,
    width: f32,
    alpha: f32,
}
#[derive(Clone, Copy, PartialEq)]
struct TrackInfoStyle {
    font_size: f32,
    metadata_line: Pixels,
}

impl TrackInfoStyle {
    const BADGE_PADDING_Y: f32 = 4.8;
    const BADGE_MARGIN_Y: f32 = 4.;

    fn new(height: f32, window: &Window, cx: &App) -> Self {
        let font_size = (14. * height / 1080.).clamp(12., 16.);
        let metadata_line =
            crate::typography::normal_line_height(&app_font(cx), font_size * 1.2, window);
        Self {
            font_size,
            metadata_line,
        }
    }

    fn gap(self) -> f32 {
        self.font_size * 0.5
    }
    fn title_line(self) -> f32 {
        self.font_size * 2.5
    }

    fn height(self, has_album: bool) -> f32 {
        let metadata_rows = if has_album { 2. } else { 1. };
        let badge_row = self.font_size + 2. * (1. + Self::BADGE_PADDING_Y + Self::BADGE_MARGIN_Y);
        self.title_line()
            + badge_row
            + metadata_rows * f32::from(self.metadata_line)
            + (metadata_rows + 1.) * self.gap()
    }
}

#[derive(PartialEq)]
struct VisualKey {
    width: f32,
    height: f32,
    cover: Option<Cover>,
    info: Option<InfoPlacement>,
    info_style: TrackInfoStyle,
    scene_alpha: f32,
    controls_alpha: f32,
    solid: Rgba,
    blur: bool,
    mode: PlayerLayout,
    ink: u32,
    title: String,
    artist: String,
    album: String,
    source: Option<&'static str>,
    quality: Option<&'static str>,
    lyric_format: Option<&'static str>,
}
struct VisualFrame {
    #[cfg(windows)]
    motion_cover: Entity<super::motion_cover::MotionCover>,
    key: VisualKey,
    images: [Option<Arc<RenderImage>>; 4],
}
impl VisualFrame {
    fn same(&self, other: &Self) -> bool {
        self.key == other.key
            && self
                .images
                .iter()
                .zip(&other.images)
                .all(|(a, b)| match (a, b) {
                    (None, None) => true,
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    _ => false,
                })
    }
    fn track_info(&self) -> Div {
        let style = self.key.info_style;
        let info_size = style.font_size;
        let ink = self.key.ink;
        div()
            .flex()
            .flex_col()
            .gap(px(style.gap()))
            .when(self.key.mode == PlayerLayout::FullLyric, |el| {
                el.items_center().text_center()
            })
            .child(
                div()
                    .text_size(px(info_size * 2.))
                    .line_height(px(style.title_line()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(crate::typography::label(self.key.title.clone())),
            )
            .child(
                div()
                    .my(px(TrackInfoStyle::BADGE_MARGIN_Y))
                    .flex()
                    .gap(px(6.))
                    .children(
                        [
                            self.key.source,
                            Some(self.key.quality.unwrap_or("—")),
                            Some(self.key.lyric_format.unwrap_or("NO-LRC")),
                        ]
                        .into_iter()
                        .flatten()
                        .map(|label| {
                            div()
                                .px(px(6.))
                                .py(px(TrackInfoStyle::BADGE_PADDING_Y))
                                .border_1()
                                .border_color(tint(ink, 0.3))
                                .rounded(px(6.))
                                .text_color(tint(ink, 0.6))
                                .text_size(px(info_size))
                                .line_height(px(info_size))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .when(matches!(label, "Lossless" | "Hi-Res"), |el| {
                                    el.child(
                                        icon(Icon::Lossless, info_size * 1.4, ink)
                                            .h(px(info_size))
                                            .opacity(0.6),
                                    )
                                })
                                .child(label)
                        }),
                    ),
            )
            .child(self.metadata(Icon::Mic, &self.key.artist, info_size, style.metadata_line))
            .when(!self.key.album.is_empty(), |el| {
                el.child(self.metadata(Icon::Disc, &self.key.album, info_size, style.metadata_line))
            })
    }

    fn metadata(&self, glyph: Icon, text: &str, font: f32, line_height: Pixels) -> Div {
        div()
            .h(line_height)
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(font * 1.2))
            .line_height(line_height)
            .text_color(tint(self.key.ink, 0.6))
            .child(icon(glyph, font * 1.2, self.key.ink).opacity(0.4))
            .child(div().truncate().child(text.to_owned()))
    }
}
#[derive(Default)]
pub(super) struct FullVisuals {
    frame: Option<VisualFrame>,
}
impl FullVisuals {
    fn configure(&mut self, frame: VisualFrame, cx: &mut Context<Self>) {
        if self.frame.as_ref().is_none_or(|old| !old.same(&frame)) {
            self.frame = Some(frame);
            cx.notify();
        }
    }
    pub(super) fn clear(&mut self, cx: &mut Context<Self>) {
        if self.frame.take().is_some() {
            cx.notify();
        }
    }
}
impl Render for FullVisuals {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some(frame) = &self.frame else {
            return div();
        };
        let VisualKey {
            width,
            height,
            scene_alpha,
            controls_alpha,
            ..
        } = frame.key;
        let mut view = div()
            .size_full()
            .absolute()
            .inset_0()
            .bg(frame.key.solid)
            .child(div().absolute().inset_0().bg(tint(tokens::BLACK, 0.5)));
        if frame.key.blur {
            if let Some(image) = frame.images[0].as_ref().filter(|_| scene_alpha < 1.) {
                view = view.child(
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(1. - scene_alpha)
                        .child(img(image.clone()).w(px(width)).h(px(height))),
                );
            }
            if let Some(image) = &frame.images[1] {
                view = view.child(
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(scene_alpha)
                        .child(img(image.clone()).w(px(width)).h(px(height))),
                );
            }
            view = view.child(div().absolute().inset_0().bg(tint(tokens::BLACK, 0.5)));
        }
        if frame.key.mode == PlayerLayout::FullCover {
            if let Some(image) = &frame.images[2] {
                view = view.child(
                    img(image.clone())
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(width * 0.6))
                        .h(px(height)),
                );
            }
            view = view
                .child(edge_shade(true).opacity(controls_alpha))
                .child(edge_shade(false).opacity(controls_alpha));
        } else if let Some(Cover {
            center_x: center,
            center_y,
            edge,
            radius,
        }) = frame.key.cover
        {
            let artwork = match &frame.images[3] {
                Some(image) => div()
                    .size(px(edge))
                    .rounded(px(radius))
                    .overflow_hidden()
                    .child(
                        img(image.clone())
                            .size_full()
                            .rounded(px(radius))
                            .object_fit(ObjectFit::Cover),
                    ),
                None => cover(edge, radius),
            };
            view = view.child(
                div()
                    .absolute()
                    .left(px(center - edge / 2.))
                    .top(px(center_y - edge / 2.))
                    .rounded(px(radius))
                    .shadow(vec![if frame.key.mode == PlayerLayout::Apple {
                        BoxShadow {
                            inset: false,
                            color: tint(tokens::BLACK, 0.3),
                            offset: point(px(0.), px(16.)),
                            blur_radius: px(40.),
                            spread_radius: px(0.),
                        }
                    } else {
                        BoxShadow {
                            inset: false,
                            color: tint(tokens::BLACK, 0.1),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(20.),
                            spread_radius: px(10.),
                        }
                    }])
                    .child({
                        #[cfg(windows)]
                        let artwork = artwork
                            .relative()
                            .rounded(px(radius))
                            .overflow_hidden()
                            .child(div().absolute().inset_0().child(frame.motion_cover.clone()));
                        artwork
                    }),
            );
        }
        let Some(placement) = &frame.key.info else {
            return view;
        };
        let info = frame
            .track_info()
            .absolute()
            .left(px(placement.x))
            .top(px(placement.y))
            .w(px(placement.width))
            .opacity(placement.alpha);
        view.child(info)
    }
}
