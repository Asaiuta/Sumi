use super::*;
use crate::assets::Icon;
use crate::theme::tokens;

mod apple;
mod layout;
mod layout_picker;
mod marquee;
mod metadata;
pub(super) use layout::{AppleColumn, LayoutMotion, LayoutPresentation};
use layout::{Cover, CoverPresentation, FullLayout, LyricVisibility};
pub(super) use layout_picker::LayoutPicker;
use metadata::TrackMetadata;
pub(super) use metadata::{MetadataRequest, local_track};

fn cover_button(
    id: &'static str,
    label: &str,
    icon: Icon,
    edge: f32,
    ink: u32,
) -> crate::controls::ActionButton {
    circle(id, label, icon, edge, ink).hover_fill(0.1)
}

impl PlayerView {
    pub(super) fn full_player(
        &mut self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let preferences = cx.global::<crate::preferences::Preferences>();
        let mode = preferences.player_layout;
        let fullscreen_cover = mode == PlayerLayout::FullCover;
        let show_playback_source = preferences.show_playback_source;
        let background = preferences.player_background;
        let metadata = self.metadata(show_playback_source);
        let mut layout = FullLayout::new(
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
        layout.fit_apple_metadata(height, metadata.album.is_some(), metadata.alias.is_some());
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
            if self.immersive.read(cx).active() && !self.layout_picker.is_open() {
                0.
            } else {
                1.
            },
            crate::controls::standard(400),
            window,
            cx,
        );
        let control_regions = immersive::ControlRegions::default();
        let images = self.images.read(cx).frame(cx.reduce_motion());
        if images.animating() {
            window.request_animation_frame();
        }
        let cover = layout.cover.map(|mut cover| {
            cover.center_x = motion::transition(
                if mode == PlayerLayout::Apple {
                    "apple-cover-center"
                } else {
                    "classic-cover-center"
                },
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
                64. + info_style.height(metadata.album.is_some(), metadata.alias.is_some()) + 24.
            }
            _ => 56.,
        };
        let target = LayoutPresentation {
            cover: if fullscreen_cover {
                Some(CoverPresentation::fullscreen(width, height))
            } else {
                painted_cover.map(CoverPresentation::square)
            },
            lyrics: point(px(layout.lyric_left), px(lyric_top)),
        };
        let layout_moving = self.layout_motion.is_some();
        let (presentation, layout_progress) =
            self.layout_motion.as_ref().map_or((target, 1.), |motion| {
                window.request_animation_frame();
                let progress = motion.progress();
                (motion.sample(target, progress), progress)
            });
        if self.full {
            self.layout_presentation = Some(presentation);
        }
        // Keep moving text legible while the layout reflows and the controls change.
        let layout_alpha = 0.45 + 0.55 * layout_progress;
        let lyric_offset = presentation.lyrics - target.lyrics;
        let info = match mode {
            PlayerLayout::Classic => cover.map(|cover| InfoPlacement {
                x: cover.center_x - cover.edge / 2. + 8.,
                y: cover.center_y + cover.edge / 2. + 24.,
                width: cover.edge - 16.,
                alpha: layout_alpha,
            }),
            PlayerLayout::FullLyric => Some(InfoPlacement {
                x: 80.,
                y: 64.,
                width: width - 160.,
                alpha: lyric_alpha * layout_alpha,
            }),
            PlayerLayout::FullCover => Some(InfoPlacement {
                x: layout.lyric_left + lyric_font,
                y: 64.,
                width: width - layout.lyric_left - 80. - lyric_font,
                alpha: lyric_alpha * layout_alpha,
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
        let player = cx.entity().downgrade();
        let apple_metadata = (mode == PlayerLayout::Apple).then(|| metadata.clone());
        let visuals_changed = self.full_visuals.update(cx, |view, _| {
            view.configure(VisualFrame {
                key: VisualKey {
                    artwork: presentation.cover,
                    layout_moving,
                    cover_hidden: self.full_cover.is_hidden(),
                    info,
                    info_style,
                    controls_alpha,
                    solid: solid.0,
                    background,
                    mode,
                    ink,
                    title: self.snapshot.playback.title.clone(),
                    metadata,
                },
                player: player.clone(),
                #[cfg(windows)]
                motion_cover: self.motion_cover.clone(),
                shared_cover: self.full_cover.clone(),
                fluid_background: self.fluid_background.clone(),
                images,
            })
        });
        let visuals_style = StyleRefinement::default().absolute().size_full();
        // This frame's transition and artwork inputs are sampled during the parent draw.
        let visuals = if visuals_changed {
            self.full_visuals.clone().cached(visuals_style)
        } else {
            self.full_visuals
                .clone()
                .independently_cached(visuals_style)
        };
        let mut view = div()
            .id("full-player-surface")
            .font(app_font(cx))
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(solid.0)
            .text_color(rgb(ink))
            .child(visuals)
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .w_full()
                    .h(px(80.))
                    .child(self.spectrum.clone()),
            )
            .child(
                control_regions.track(
                    crate::window_chrome::drag_region()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(56.)),
                ),
            )
            .when(mode == PlayerLayout::Classic || fullscreen_cover, |el| {
                el.child(
                    control_regions.track(
                        div()
                            .absolute()
                            .left(px(12.))
                            .top(px(8.))
                            .occlude()
                            .opacity(controls_alpha * layout_alpha)
                            .when(controls_alpha * layout_alpha < 0.001, |el| el.invisible())
                            .child(self.lyric_toggle(mode, cx)),
                    ),
                )
            })
            .when(mode == PlayerLayout::Apple, |el| {
                el.child(
                    control_regions.track(self.collapse_handle(width, cx).opacity(layout_alpha)),
                )
            })
            .child(
                control_regions.track(
                    div()
                        .absolute()
                        .right(px(12.))
                        .top(px(8.))
                        .occlude()
                        .opacity(controls_alpha)
                        .when(controls_alpha < 0.001, |el| el.invisible())
                        .flex()
                        .gap(px(12.))
                        .child(self.layout_picker.render(mode, ink, window, cx))
                        .child(
                            cover_button(
                                "full-fullscreen",
                                "assets.enter_full_screen",
                                Icon::Maximize,
                                40.,
                                ink,
                            )
                            .glyph(20.)
                            .on_click(|_, window, _| window.toggle_fullscreen()),
                        )
                        .child(
                            cover_button("full-minimize", "assets.minimize", Icon::Minus, 40., ink)
                                .glyph(16.)
                                .on_click(|_, window, _| window.minimize_window()),
                        )
                        .child(
                            cover_button(
                                "full-maximize",
                                "assets.maximize",
                                Icon::Square,
                                40.,
                                ink,
                            )
                            .glyph(16.)
                            .on_click(|_, window, _| {
                                crate::window_chrome::toggle_maximize(window);
                            }),
                        )
                        .child(
                            cover_button("full-close", "account.close", Icon::Close, 40., ink)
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
                ),
            );
        if lyric_alpha * layout_alpha > 0. {
            view = view.child(
                self.lyric_panel(
                    layout.lyric_left,
                    width,
                    height,
                    lyric_top,
                    lyric_bottom,
                    cx,
                )
                .left(px(layout.lyric_left) + lyric_offset.x)
                .top(px(lyric_top) + lyric_offset.y)
                .opacity(lyric_alpha * layout_alpha),
            );
        } else {
            self.lyric_view.update(cx, |view, _| view.deactivate());
        }
        if !layout.centered && !self.queue {
            view = view.child(self.lyric_actions(height, window, cx));
        }
        let bottom_alpha = layout_alpha
            * if mode == PlayerLayout::Apple {
                1.
            } else {
                controls_alpha
            };
        let controls = if let Some((column, cover)) = layout.apple.zip(cover) {
            self.apple_controls(
                column,
                cover,
                apple_metadata.as_ref().expect("Apple column has metadata"),
                &control_regions,
                window,
                cx,
            )
            .into_any_element()
        } else {
            control_regions
                .track(self.bottom_bar(&layout, window, cx))
                .into_any_element()
        };
        let lyric_hover = Bounds::from_corners(
            point(
                px(if mode == PlayerLayout::FullLyric {
                    0.
                } else {
                    layout.lyric_left
                }),
                px(56.),
            ),
            point(px(width), px(height - lyric_bottom)),
        );
        view.child(
            div()
                .absolute()
                .inset_0()
                .opacity(bottom_alpha)
                .when(bottom_alpha < 0.001, |el| el.invisible())
                .child(controls),
        )
        .child(self.track_full_pointer(control_regions, lyric_hover, cx))
    }

    fn track_full_pointer(
        &self,
        controls: immersive::ControlRegions,
        lyric_hover: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let moved = cx.listener(
            move |this, &(lyric_hovered, over_controls): &(bool, bool), _, cx| {
                if this.full && this.visible {
                    this.set_lyric_actions_hovered(lyric_hovered, cx);
                    this.immersive
                        .update(cx, |mode, cx| mode.pointer_moved(over_controls, cx));
                }
            },
        );
        let left = std::rc::Rc::new(cx.listener(|this, _: &(), _, cx| {
            if this.full && this.visible {
                this.set_lyric_actions_hovered(false, cx);
                this.immersive.update(cx, |mode, cx| mode.pointer_left(cx));
            }
        }));
        #[cfg(windows)]
        let had_pointer = self.immersive.read(cx).has_pointer();
        // Capture once per move. Occluding child hitboxes still own their clicks.
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                #[cfg(windows)]
                if had_pointer && !window.is_window_hovered() {
                    let left = left.clone();
                    window.defer(cx, move |window, cx| {
                        if !window.is_window_hovered()
                            && crate::platform::cursor_left_client(window)
                        {
                            left(&(), window, cx);
                        }
                    });
                }
                let exit_on_move = left.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if bounds.contains(&event.position) {
                        let lyric_hovered = lyric_hover.contains(&(event.position - bounds.origin));
                        let over_controls = controls.contains(&event.position);
                        moved(&(lyric_hovered, over_controls), window, cx);
                    } else if !Bounds::new(Point::default(), window.viewport_size())
                        .contains(&event.position)
                    {
                        exit_on_move(&(), window, cx);
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        left(&(), window, cx);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    fn set_lyric_actions_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.full_hovered != hovered {
            self.full_hovered = hovered;
            cx.notify();
        }
    }

    fn lyric_toggle(
        &self,
        mode: PlayerLayout,
        cx: &mut Context<Self>,
    ) -> crate::controls::ActionButton {
        let apple = mode == PlayerLayout::Apple;
        let visible = !self.pure && !self.queue && !self.snapshot.lyrics.lines.is_empty();
        cover_button(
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
        .content_opacity(if apple && visible {
            1.
        } else if apple {
            0.5
        } else {
            1.
        })
        .fill(if apple && visible { 0.08 } else { 0. })
        .hover_fill(if apple && visible { 0.14 } else { 0.1 })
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
                        cover_button(
                            "close-player",
                            "assets.close_full_player",
                            Icon::ChevronDown,
                            40.,
                            ink,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.mode(false, window, cx))),
                    )
                    .child(
                        crate::likes::for_track(
                            "full-like",
                            &self.client,
                            crate::likes::playback_id(&self.snapshot.playback),
                            40.,
                            20.,
                            ink,
                        )
                        .ghost(ink)
                        .hover_fill(0.1),
                    )
                    .child(
                        cover_button(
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
                                    cover_button(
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
                            cover_button(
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
        let style_changed = slider.update(cx, |slider, cx| {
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
        let width = px(rail.width);
        let height = px(rail.height);
        let container = div().w(width).h(height);
        if slider != &self.full_slider {
            return container.child(slider.clone());
        }
        let style = StyleRefinement::default().w(width).h(height);
        // Rebuild in this draw when the parent supplies a new rail style.
        let slider = if style_changed {
            slider.clone().cached(style)
        } else {
            slider.clone().independently_cached(style)
        };
        container.child(slider)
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
    alias_line: Pixels,
}

impl TrackInfoStyle {
    const BADGE_PADDING_Y: f32 = 4.8;
    const BADGE_MARGIN_Y: f32 = 4.;

    fn new(height: f32, window: &Window, cx: &App) -> Self {
        let font_size = (14. * height / 1080.).clamp(12., 16.);
        let metadata_line =
            crate::typography::normal_line_height(&app_font(cx), font_size * 1.2, window);
        let alias_line =
            crate::typography::normal_line_height(&app_font(cx), font_size * 1.4, window);
        Self {
            font_size,
            metadata_line,
            alias_line,
        }
    }

    fn gap(self) -> f32 {
        self.font_size * 0.5
    }
    fn title_line(self) -> f32 {
        self.font_size * 2.5
    }

    fn height(self, has_album: bool, has_alias: bool) -> f32 {
        let metadata_rows = 1. + f32::from(u8::from(has_album));
        let badge_row = self.font_size + 2. * (1. + Self::BADGE_PADDING_Y + Self::BADGE_MARGIN_Y);
        self.title_line()
            + badge_row
            + if has_alias {
                f32::from(self.alias_line)
            } else {
                0.
            }
            + metadata_rows * f32::from(self.metadata_line)
            + (metadata_rows + 1. + f32::from(has_alias)) * self.gap()
    }
}

#[derive(PartialEq)]
struct VisualKey {
    artwork: Option<CoverPresentation>,
    layout_moving: bool,
    cover_hidden: bool,
    info: Option<InfoPlacement>,
    info_style: TrackInfoStyle,
    controls_alpha: f32,
    solid: Rgba,
    background: crate::preferences::PlayerBackground,
    mode: PlayerLayout,
    ink: u32,
    title: String,
    metadata: TrackMetadata,
}
struct VisualFrame {
    player: WeakEntity<PlayerView>,
    #[cfg(windows)]
    motion_cover: Entity<super::motion_cover::MotionCover>,
    shared_cover: crate::shared_cover::Anchor,
    fluid_background: Entity<super::fluid::Fluid>,
    key: VisualKey,
    images: super::images::Frame,
}
impl VisualFrame {
    fn same(&self, other: &Self) -> bool {
        self.key == other.key && self.images.same(&other.images)
    }

    fn artwork(&self, cover: CoverPresentation) -> Div {
        let bounds = cover.bounds;
        let radius = px(cover.radius);
        let square = cover.mask == 0. && !self.key.layout_moving;
        let current = self.images.cover.current.as_ref();
        let previous = self.images.cover.previous.as_ref();
        let current_mask = self.images.masked_cover.current.as_ref();
        let previous_mask = self.images.masked_cover.previous.as_ref();
        if !square || current.is_none() || previous.is_some() {
            self.shared_cover.invalidate();
        }

        let mut artwork = div()
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .rounded(radius)
            .opacity(cover.opacity);
        if square && !self.key.cover_hidden {
            let (opacity, y, blur, spread) = if self.key.mode == PlayerLayout::Apple {
                (0.3, 16., 40., 0.)
            } else {
                (0.1, 0., 20., 10.)
            };
            artwork = artwork.shadow(vec![BoxShadow {
                inset: false,
                color: tint(tokens::BLACK, opacity),
                offset: point(px(0.), px(y)),
                blur_radius: px(blur),
                spread_radius: px(spread),
            }]);
        }

        let mask_weight = if current_mask.is_some() {
            cover.mask
        } else {
            0.
        };
        let raw_weight = 1. - mask_weight;
        let mask_alpha = self.images.masked_cover.progress;
        let cover_alpha = self.images.cover.progress;
        let mut image = div().relative().size_full().overflow_hidden();
        if mask_weight > 0. {
            if let Some(previous) = previous_mask {
                image = image.child(
                    img(previous.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(radius)
                        .object_fit(ObjectFit::Fill)
                        .opacity(mask_weight * (1. - mask_alpha)),
                );
            }
            if let Some(current) = current_mask {
                let alpha = if previous_mask.is_some() {
                    mask_alpha
                } else {
                    1.
                };
                image = image.child(
                    img(current.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(radius)
                        .object_fit(ObjectFit::Fill)
                        .opacity(mask_weight * alpha),
                );
            }
        }

        if raw_weight > 0. {
            if let Some(previous) = previous {
                image = image.child(
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(raw_weight * (1. - cover_alpha))
                        .child(
                            img(previous.clone())
                                .size_full()
                                .rounded(radius)
                                .object_fit(ObjectFit::Cover),
                        ),
                );
            }
            let current_alpha = if previous.is_some() { cover_alpha } else { 1. };
            let current_image = match current {
                Some(current) if square && previous.is_none() => {
                    anchored_cover(self.shared_cover.clone(), current.clone(), cover.radius)
                        .into_any_element()
                }
                Some(current) => img(current.clone())
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => img("song.jpg")
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
            };
            image = image.child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(raw_weight * current_alpha)
                    .child(current_image),
            );
        }
        #[cfg(windows)]
        if square && !self.key.cover_hidden {
            image = image.child(div().absolute().inset_0().child(self.motion_cover.clone()));
        }
        artwork.child(image)
    }
    fn track_info(&self) -> Div {
        let style = self.key.info_style;
        let size = style.font_size;
        let ink = self.key.ink;
        let metadata = &self.key.metadata;
        div()
            .flex()
            .flex_col()
            .gap(px(style.gap()))
            .when(self.key.mode == PlayerLayout::FullLyric, |el| {
                el.items_center().text_center()
            })
            .child(marquee::Title {
                text: self.key.title.clone(),
                size: size * 2.,
                height: style.title_line(),
                weight: FontWeight::SEMIBOLD,
                color: rgb(ink).into(),
                centered: self.key.mode == PlayerLayout::FullLyric,
            })
            .when_some(metadata.alias.as_ref(), |el, alias| {
                el.child(
                    div()
                        .max_w_full()
                        .truncate()
                        .h(style.alias_line)
                        .text_size(px(size * 1.4))
                        .line_height(style.alias_line)
                        .text_color(tint(ink, 0.4))
                        .child(alias.clone()),
                )
            })
            .child(
                metadata
                    .badges(size, ink, &self.player)
                    .my(px(TrackInfoStyle::BADGE_MARGIN_Y)),
            )
            .child(
                self.metadata_row(Icon::Mic)
                    .child(metadata.artists(ink, &self.player, false)),
            )
            .when_some(metadata.album.as_ref(), |el, album| {
                el.child(self.metadata_row(Icon::Disc).child(album.render(
                    "full-album",
                    ink,
                    &self.player,
                )))
            })
    }

    fn metadata_row(&self, glyph: Icon) -> Div {
        let style = self.key.info_style;
        let size = style.font_size * 1.2;
        let ink = self.key.ink;
        div()
            .max_w_full()
            .min_w_0()
            .h(style.metadata_line)
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(size))
            .line_height(style.metadata_line)
            .text_color(tint(ink, 0.6))
            .child(icon(glyph, size, ink).opacity(0.4).flex_shrink_0())
    }
}
#[derive(Default)]
pub(super) struct FullVisuals {
    frame: Option<VisualFrame>,
}
impl FullVisuals {
    fn configure(&mut self, frame: VisualFrame) -> bool {
        let changed = self.frame.as_ref().is_none_or(|old| !old.same(&frame));
        if changed {
            self.frame = Some(frame);
        }
        changed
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
        let controls_alpha = frame.key.controls_alpha;
        let mut view = div().size_full().absolute().inset_0().bg(frame.key.solid);
        if frame.key.background == crate::preferences::PlayerBackground::Fluid {
            view = view
                .child(div().absolute().inset_0().bg(tint(tokens::BLACK, 0.5)))
                .child(
                    frame
                        .fluid_background
                        .clone()
                        .cached(StyleRefinement::default().absolute().inset_0().size_full()),
                );
        }
        if frame.key.background == crate::preferences::PlayerBackground::Blur {
            let background = &frame.images.background;
            if let Some(image) = background
                .previous
                .as_ref()
                .filter(|_| background.progress < 1.)
            {
                view = view.child(
                    img(image.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                );
            }
            if let Some(image) = &background.current {
                view = view.child(
                    img(image.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .opacity(background.progress),
                );
            }
        }
        if frame.key.background != crate::preferences::PlayerBackground::Fluid {
            view = view.child(div().absolute().inset_0().bg(tint(tokens::BLACK, 0.5)));
        }
        if let Some(cover) = frame.key.artwork {
            view = view.child(frame.artwork(cover));
            let shade = cover.mask * cover.opacity * controls_alpha;
            if shade > 0. {
                view = view
                    .child(edge_shade(true).opacity(shade))
                    .child(edge_shade(false).opacity(shade));
            }
        } else {
            frame.shared_cover.invalidate();
        }
        let Some(placement) = &frame.key.info else {
            return view;
        };
        if placement.alpha < 0.001 {
            return view;
        }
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
