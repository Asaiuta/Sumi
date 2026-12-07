//! Crop zoomed artwork in the image primitive, preserving the stationary rounded mask.
use gpui_kit::{base::motion, prelude::FluentBuilder, *};
use std::sync::{Arc, OnceLock};

pub fn fallback(artist: bool) -> Arc<Image> {
    static SONG: OnceLock<Arc<Image>> = OnceLock::new();
    static ARTIST: OnceLock<Arc<Image>> = OnceLock::new();
    let (slot, bytes): (_, &[u8]) = if artist {
        (&ARTIST, include_bytes!("../assets/artist.jpg"))
    } else {
        (&SONG, include_bytes!("../assets/song.jpg"))
    };
    slot.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes.to_vec())))
        .clone()
}

pub fn zoomed(
    source: Option<Arc<RenderImage>>,
    artist: bool,
    edge: f32,
    radius: f32,
    scale: f32,
) -> impl IntoElement {
    cover_layer(source, artist, radius, scale, None).size(px(edge))
}

pub fn loaded_opacity(
    id: impl Into<motion::TransitionId>,
    loaded: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    motion::transition(
        id,
        if loaded { 1. } else { 0. },
        crate::controls::ease(200),
        window,
        cx,
    )
}

pub fn zoomed_shared(
    source: Option<Arc<RenderImage>>,
    artist: bool,
    edge: f32,
    radius: f32,
    scale: f32,
    anchor: Option<crate::shared_cover::Anchor>,
    opacity: f32,
) -> impl IntoElement {
    let blending = source.is_some() && opacity < 1.;
    let placeholder = anchor.clone();
    div()
        .size(px(edge))
        .relative()
        .when(blending, |cover| {
            cover.child(
                canvas(
                    move |_, window, cx| fallback(artist).use_render_image(window, cx),
                    move |bounds, image, window, _| {
                        if let Some(image) = image
                            && !placeholder
                                .as_ref()
                                .is_some_and(crate::shared_cover::Anchor::is_hidden)
                        {
                            paint(bounds, radius, scale, image, window);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
        })
        .child(
            div()
                .size_full()
                .opacity(if blending { opacity } else { 1. })
                .child(cover_layer(source, artist, radius, scale, anchor).size_full()),
        )
}

fn cover_layer(
    source: Option<Arc<RenderImage>>,
    artist: bool,
    radius: f32,
    scale: f32,
    anchor: Option<crate::shared_cover::Anchor>,
) -> impl IntoElement + Styled {
    canvas(
        move |_, window, cx| source.or_else(|| fallback(artist).use_render_image(window, cx)),
        move |bounds, image, window, _| {
            let hidden = anchor
                .as_ref()
                .is_some_and(|anchor| record_anchor(anchor, bounds, radius, image.clone(), window));
            if let Some(image) = image
                && !hidden
            {
                paint(bounds, radius, scale, image, window);
            }
        },
    )
}

pub fn detail(
    source: Option<Arc<RenderImage>>,
    artist: bool,
    edge: f32,
    anchor: Option<crate::shared_cover::Anchor>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let loaded = source.is_some();
    let opacity = loaded_opacity("detail-cover-loaded", loaded, window, cx);
    let image = source.or_else(|| fallback(artist).use_render_image(window, cx));
    let hidden = anchor.as_ref().is_some_and(|anchor| anchor.is_hidden());
    let mut cover = div().size(px(edge)).flex_shrink_0();
    if let Some(anchor) = anchor {
        let image = image.clone();
        cover = cover.child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    record_anchor(&anchor, bounds, detail_radius(artist, edge), image, window);
                },
            )
            .absolute()
            .size_full(),
        );
    }
    if let Some(image) = image
        && !hidden
    {
        let key = if artist {
            "detail-artist-cover"
        } else {
            "detail-cover"
        };
        let view =
            window.use_keyed_state((key, image.id.0), cx, |_, _| DetailCover { image, artist });
        if loaded && opacity < 1. {
            let fallback = fallback(artist).use_render_image(window, cx);
            cover = cover.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        if let Some(image) = fallback.clone() {
                            paint(
                                bounds,
                                detail_radius(artist, bounds.size.width.into()),
                                1.,
                                image,
                                window,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        cover = cover.child(
            div()
                .size_full()
                .opacity(if loaded { opacity } else { 1. })
                .child(view.independently_cached(StyleRefinement::default().size_full())),
        );
    }
    cover.relative()
}

struct DetailCover {
    image: Arc<RenderImage>,
    artist: bool,
}

impl Render for DetailCover {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let image = self.image.clone();
        let artist = self.artist;
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                crate::render_probe::record(crate::render_probe::DETAIL_COVER);
                paint(
                    bounds,
                    detail_radius(artist, bounds.size.width.into()),
                    1.,
                    image,
                    window,
                );
            },
        )
        .size_full()
    }
}

fn detail_radius(artist: bool, edge: f32) -> f32 {
    if artist { edge / 2. } else { 12. }
}

fn record_anchor(
    anchor: &crate::shared_cover::Anchor,
    bounds: Bounds<Pixels>,
    radius: f32,
    image: Option<Arc<RenderImage>>,
    window: &Window,
) -> bool {
    let overlap = bounds.intersect(&window.content_mask().bounds);
    let visible = overlap.size.width > px(0.) && overlap.size.height > px(0.);
    anchor.record_visible(
        window.transform_bounds(bounds),
        radius * window.paint_transform().scale_factor(),
        image,
        visible,
    )
}

fn paint(
    bounds: Bounds<Pixels>,
    radius: f32,
    scale: f32,
    image: Arc<RenderImage>,
    window: &mut Window,
) {
    let fitted = ObjectFit::Cover.get_bounds(bounds, image.size(0));
    let size = fitted.size.map(|value| value * scale);
    let image_bounds = Bounds {
        origin: fitted.center() - point(size.width / 2., size.height / 2.),
        size,
    };
    if let Err(error) = window.paint_image(
        bounds,
        image_bounds,
        Corners::all(px(radius)),
        image,
        0,
        false,
    ) {
        log::error!("Cannot paint cover: {error}");
    }
}
