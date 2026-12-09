//! The title row remains clean when the adjacent subtitle clock changes.
use super::*;
use std::{cell::RefCell, rc::Rc};

const MARQUEE_DELAY: Duration = Duration::from_secs(2);
const MARQUEE_SPEED: f32 = 30.;
const MARQUEE_GAP: Pixels = px(50.);

struct Marquee {
    start: Instant,
    _wake: Task<()>,
}

pub(super) struct Heading {
    client: Arc<Client>,
    player: WeakEntity<PlayerView>,
    title: String,
    displayed_title: String,
    marquee: Rc<RefCell<Option<Marquee>>>,
    identity: Option<crate::selection::TrackRef>,
    active: bool,
    compact: bool,
    ink: u32,
    muted: u32,
    likes_revision: (u64, u64),
    _updates: Task<()>,
}
impl Heading {
    pub fn new(
        client: Arc<Client>,
        player: WeakEntity<PlayerView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let updates = client
            .updates
            .subscribe(crate::updates::PLAYBACK | crate::updates::LIKES);
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let mut heading = Self {
            client,
            player,
            title: String::new(),
            displayed_title: String::new(),
            marquee: Rc::default(),
            identity: None,
            active: false,
            compact: false,
            ink: 0,
            muted: 0,
            likes_revision: (0, 0),
            _updates: task,
        };
        heading.refresh(cx);
        heading
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.client.state.snapshot();
        let playback = &snapshot.playback;
        let likes_revision = (
            self.client.likes.snapshot().revision,
            self.client.online_likes.snapshot().revision,
        );
        let identity = crate::likes::playback_id(playback);
        if self.title != playback.title
            || self.identity != identity
            || self.likes_revision != likes_revision
        {
            self.title = playback.title.clone();
            self.identity = identity;
            self.likes_revision = likes_revision;
            cx.notify();
        }
    }
    pub fn configure(
        &mut self,
        active: bool,
        compact: bool,
        ink: u32,
        muted: u32,
        cx: &mut Context<Self>,
    ) {
        if self.active != active
            || self.compact != compact
            || self.ink != ink
            || self.muted != muted
        {
            self.active = active;
            self.compact = compact;
            self.ink = ink;
            self.muted = muted;
            if !active {
                self.marquee.borrow_mut().take();
            }
            cx.notify();
        }
    }

    fn show_latest_title(&mut self) {
        self.displayed_title.clone_from(&self.title);
        self.marquee.borrow_mut().take();
    }

    fn title_element(&self, opacity: f32, window: &Window, cx: &Context<Self>) -> AnyElement {
        let title: SharedString = self.displayed_title.replace(['\r', '\n'], " ").into();
        let slide = px(-5. * (1. - opacity));
        let (font_size, line_height, weight) = if self.compact {
            (px(14.), px(17.5), FontWeight::MEDIUM)
        } else {
            (px(16.), px(22.), FontWeight::BOLD)
        };
        let mut font = app_font(cx);
        font.weight = weight;
        let runs = crate::typography::runs(&title, font, window.text_style().color);
        let line = window
            .text_system()
            .shape_line(title.clone(), font_size, &runs, None);
        let text_width = line.width();
        let viewport = div()
            .w(text_width.ceil())
            .h(line_height)
            .min_w_0()
            .mr(px(4.))
            .overflow_hidden()
            .opacity(opacity);
        if !self.active || cx.reduce_motion() {
            self.marquee.borrow_mut().take();
            return viewport
                .child(
                    div()
                        .w_full()
                        .relative()
                        .left(slide)
                        .text_size(font_size)
                        .line_height(line_height)
                        .font_weight(weight)
                        .truncate()
                        .child(crate::typography::label(title)),
                )
                .into_any_element();
        }

        // Flex layout reserves the action buttons before the canvas sees its viewport.
        let state = self.marquee.clone();
        let heading = cx.weak_entity();
        viewport
            .id("bar-track-title")
            .role(Role::Label)
            .aria_label(title)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let mut state = state.borrow_mut();
                        let cycle = text_width + MARQUEE_GAP;
                        let mut offset = px(0.);
                        if bounds.size.width > px(0.) && text_width > bounds.size.width {
                            let now = Instant::now();
                            let marquee = state.get_or_insert_with(|| Marquee {
                                start: now + MARQUEE_DELAY,
                                _wake: cx.spawn(async move |cx| {
                                    cx.background_executor().timer(MARQUEE_DELAY).await;
                                    let _ = heading.update(cx, |_, cx| cx.notify());
                                }),
                            });
                            if now >= marquee.start {
                                let distance = (now - marquee.start).as_secs_f32() * MARQUEE_SPEED;
                                offset = px(distance % f32::from(cycle));
                                window.request_animation_frame();
                            }
                        } else {
                            state.take();
                        }

                        let origin = bounds.origin + point(slide - offset, px(0.));
                        let _ = line.paint(origin, line_height, TextAlign::Left, None, window, cx);
                        if offset + bounds.size.width > cycle {
                            let _ = line.paint(
                                origin + point(cycle, px(0.)),
                                line_height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}
impl Render for Heading {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.title != self.displayed_title
            && (self.displayed_title.is_empty() || cx.reduce_motion())
        {
            self.show_latest_title();
        }
        let leaving = self.displayed_title != self.title;
        let opacity = motion::transition(
            "bar-title-opacity",
            if leaving { 0. } else { 1. },
            crate::controls::ease(if leaving { 100 } else { 200 }),
            window,
            cx,
        );
        if leaving && opacity == 0. {
            self.show_latest_title();
            window.request_animation_frame();
        }
        let compact = self.compact;
        let button = if compact { 24. } else { 28. };
        let glyph = if compact { 16. } else { 18. };
        div()
            .w_full()
            .flex()
            .items_center()
            .min_w_0()
            .child(self.title_element(opacity, window, cx))
            .child(
                div()
                    .flex_shrink_0()
                    .my(px(-4.))
                    .child(crate::likes::for_track(
                        "bar-like",
                        &self.client,
                        self.identity.clone(),
                        button,
                        glyph,
                        self.ink,
                    )),
            )
            .child(
                div().flex_shrink_0().my(px(-4.)).child(
                    PlayerView::track_menu_button(
                        circle(
                            "bar-more",
                            "assets.more_77",
                            crate::assets::Icon::MoreHorizontal,
                            button,
                            self.muted,
                        )
                        .glyph(glyph),
                        compact,
                        self.player.clone(),
                    )
                    .anchor(Anchor::BottomLeft),
                ),
            )
    }
}
