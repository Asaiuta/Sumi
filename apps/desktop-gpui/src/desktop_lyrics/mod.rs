//! One owned overlay window, subscribed to the same playback clock and lyrics.
mod content;
mod native;
mod placement;
mod stage;
mod text;
pub(crate) mod timing;
mod toolbar;

use crate::{
    client::{Client, Command, Lyrics},
    model::Playback,
    preferences::{self, Preferences},
};
use gpui_kit::{base::motion, prelude::FluentBuilder, *};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

pub struct Controller {
    client: Arc<Client>,
    main: AnyWindowHandle,
    shell: WeakEntity<crate::shell::Shell>,
    overlay: Option<WindowHandle<DesktopLyric>>,
}
impl Global for Controller {}

pub fn init(
    client: Arc<Client>,
    main: AnyWindowHandle,
    shell: WeakEntity<crate::shell::Shell>,
    cx: &mut App,
) {
    cx.set_global(Controller {
        client,
        main,
        shell,
        overlay: None,
    });
    let main_id = main.window_id();
    cx.on_window_closed(move |cx, id| {
        if id == main_id {
            // Auxiliary windows must never keep the service/runtime alive.
            cx.quit();
        } else if cx
            .global::<Controller>()
            .overlay
            .is_some_and(|handle| handle.window_id() == id)
        {
            cx.global_mut::<Controller>().overlay = None;
            preferences::change(cx, |p| p.desktop_lyric.enabled = false);
        }
    })
    .detach();
    cx.defer(sync);
}

pub fn sync(cx: &mut App) {
    let style = cx.global::<Preferences>().desktop_lyric.clone();
    let owner = cx.global::<Controller>();
    if style.enabled == owner.overlay.is_some() {
        return;
    }
    if let Some(overlay) = cx.global_mut::<Controller>().overlay.take() {
        let _ = overlay.update(cx, |_, window, _| window.remove_window());
        return;
    }
    let client = cx.global::<Controller>().client.clone();
    let mut bounds = Bounds::centered(None, size(px(800.), px(style.height())), cx);
    if let Some(display) = cx.primary_display() {
        bounds.origin.y = display.bounds().bottom() - px(style.height() + 80.);
    }
    if let Some(saved) = style.placement {
        bounds.origin = point(px(saved.x), px(saved.y));
        bounds.size.width = px(saved.width);
    }
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            window_min_size: Some(size(px(400.), px(style.height()))),
            inactive_frame_interval: None,
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| DesktopLyric::new(client, window, cx)),
    );
    match opened {
        Ok(handle) => cx.global_mut::<Controller>().overlay = Some(handle),
        Err(error) => {
            crate::feedback::show(format!("无法打开桌面歌词：{error}"), true, cx);
            preferences::change(cx, |p| p.desktop_lyric.enabled = false);
        }
    }
}

pub fn toggle(cx: &mut App) {
    preferences::change(cx, |p| p.desktop_lyric.enabled = !p.desktop_lyric.enabled);
    sync(cx);
}

pub(super) fn focus_main(settings: bool, cx: &mut App) {
    let main = cx.global::<Controller>().main;
    let shell = cx.global::<Controller>().shell.clone();
    let _ = main.update(cx, |_, window, cx| {
        window.activate_window();
        if settings {
            let _ = shell.update(cx, |shell, cx| shell.open_external_lyrics(window, cx));
        }
    });
}

pub struct DesktopLyric {
    client: Arc<Client>,
    playback: Playback,
    lyrics: Lyrics,
    content: content::Projection,
    stage: stage::Stage,
    hovered: bool,
    unlock_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    style: preferences::DesktopLyric,
    offset_ms: i32,
    _updates: Task<()>,
    _preferences: Subscription,
    _bounds: Subscription,
    _visibility: Subscription,
    cursor_poll: Option<Task<()>>,
    wake: Option<(Instant, Task<()>)>,
    drag: Option<native::Drag>,
    placement: Option<preferences::DesktopLyricPlacement>,
    placement_save: Option<Task<()>>,
}
impl DesktopLyric {
    fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title("SPlayer Next Desktop Lyric");
        let style = cx.global::<Preferences>().desktop_lyric.clone();
        let initial = size(window.viewport_size().width, px(style.height()));
        let origin = style
            .placement
            .map(|p| point(px(p.x), px(p.y)))
            .unwrap_or_else(|| window.bounds().origin);
        native::configure(window, style.always_on_top);
        native::resize(window, initial, cx);
        native::restore_position(window, origin, cx);
        let updates = client
            .updates
            .subscribe(crate::updates::PLAYBACK | crate::updates::LYRICS);
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        let playback = this
                            .client
                            .playback
                            .lock()
                            .expect("playback state poisoned")
                            .clone();
                        let lyrics = this
                            .client
                            .lyrics
                            .lock()
                            .expect("lyrics state poisoned")
                            .clone();
                        let now = Instant::now();
                        let source_changed = this.playback.file_path != playback.file_path;
                        let seek = playback.seek_revision != this.playback.seek_revision
                            || (playback.at(now) - this.playback.at(now)).abs() > 0.5;
                        let changed = source_changed
                            || seek
                            || !crate::player::same_presentation(&this.playback, &playback)
                            || this.lyrics.revision != lyrics.revision;
                        if source_changed {
                            this.stage = stage::Stage::default();
                        } else if seek {
                            let offset = cx.global::<Preferences>().lyric_offsets.get(&playback);
                            this.stage.seek(
                                crate::lyric_clock::LyricClock::new(&playback, offset).at(now),
                            );
                        }
                        this.playback = playback;
                        this.lyrics = lyrics;
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let playback = client.playback.lock().unwrap().clone();
        let lyrics = client.lyrics.lock().unwrap().clone();
        cx.on_release(|this, cx| this.save_placement(cx)).detach();
        let mut result = Self {
            client,
            playback,
            lyrics,
            content: content::Projection::default(),
            stage: stage::Stage::default(),
            hovered: false,
            unlock_bounds: Rc::default(),
            style,
            offset_ms: 0,
            _updates: task,
            _preferences: preferences::observe_in(
                preferences::Scope::DesktopLyrics,
                window,
                cx,
                |this, window, cx| this.configure(window, cx),
            ),
            _bounds: cx.observe_window_bounds(window, |this, window, cx| {
                if window.viewport_size().height != px(this.style.height()) {
                    native::resize(
                        window,
                        size(window.viewport_size().width, px(this.style.height())),
                        cx,
                    );
                }
                this.observe_placement(window, cx);
            }),
            _visibility: cx.observe_window_visibility(window, |this, visibility, _, cx| {
                if visibility.is_visible() {
                    cx.notify();
                } else {
                    this.wake = None;
                }
            }),
            cursor_poll: None,
            wake: None,
            drag: None,
            placement: None,
            placement_save: None,
        };
        result.configure(window, cx);
        result
    }
    fn configure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let style = cx.global::<Preferences>().desktop_lyric.clone();
        let offset = cx.global::<Preferences>().lyric_offsets.get(&self.playback);
        if offset != self.offset_ms {
            self.offset_ms = offset;
            self.stage.seek(
                crate::lyric_clock::LyricClock::new(&self.playback, offset).at(Instant::now()),
            );
        }
        if style.always_on_top != self.style.always_on_top {
            native::configure(window, style.always_on_top);
        }
        self.style = style;
        if self.style.locked {
            self.drag = None;
        }
        let height = px(self.style.height());
        if window.viewport_size().height != height {
            native::resize(window, size(window.viewport_size().width, height), cx);
        }
        self.sync_cursor_poll(window, cx);
        cx.notify();
    }
    fn sync_cursor_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Locked overlays bypass native pointer dispatch. GPUI's Windows
        // visibility observer can miss a native hide/show restoration, so
        // keep this task until window release to preserve the unlock target.
        if !cfg!(target_os = "windows") {
            self.cursor_poll = None;
            return;
        }
        self.hovered = native::cursor_inside(window, self.style.locked, self.unlock_bounds.get());
        if self.cursor_poll.is_none() {
            let handle = window.window_handle();
            self.cursor_poll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                    if handle
                        .update(cx, |_, window, cx| {
                            this.update(cx, |this, cx| {
                                let hovered = native::cursor_inside(
                                    window,
                                    this.style.locked,
                                    this.unlock_bounds.get(),
                                );
                                if hovered != this.hovered {
                                    this.hovered = hovered;
                                    cx.notify();
                                }
                            })
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
    }
    fn schedule(&mut self, wake: timing::Wake, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_visible() {
            self.wake = None;
            return;
        }
        match wake {
            timing::Wake::Idle => self.wake = None,
            timing::Wake::Frame => {
                self.wake = None;
                window.request_animation_frame();
            }
            timing::Wake::At(position) => {
                let offset = cx.global::<Preferences>().lyric_offsets.get(&self.playback);
                let Some(deadline) =
                    crate::lyric_clock::LyricClock::new(&self.playback, offset).deadline(position)
                else {
                    self.wake = None;
                    return;
                };
                if self.wake.as_ref().is_some_and(|(old, _)| *old == deadline) {
                    return;
                }
                self.wake = Some((
                    deadline,
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(deadline.saturating_duration_since(Instant::now()))
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            this.wake = None;
                            cx.notify();
                        });
                    }),
                ));
            }
        }
    }
}
impl Render for DesktopLyric {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.hovered && !self.style.locked;
        let hover = motion::transition(
            "desktop-lyric-hover",
            if shown { 1. } else { 0. },
            crate::controls::ease(200),
            window,
            cx,
        );
        let offset = cx.global::<Preferences>().lyric_offsets.get(&self.playback);
        let clock = crate::lyric_clock::LyricClock::new(&self.playback, offset);
        let position = clock.at(Instant::now());
        let mut font = cx
            .global::<preferences::fonts::ResolvedFonts>()
            .desktop_lyric
            .clone();
        font.weight = FontWeight(self.style.weight);
        let items = self
            .content
            .sync(&self.playback, &self.lyrics, position, &self.style);
        let (stage, mut wake) = self
            .stage
            .render(items, &self.style, font, clock, window, cx);
        if self.playback.playing
            && position < clock.end()
            && let Some(next) = self
                .content
                .next_change(position)
                .filter(|t| *t < clock.end())
        {
            wake = wake.merge(timing::Wake::At(next));
        }
        // A word/scroll boundary beyond the track's end can never be reached.
        if matches!(wake, timing::Wake::At(next) if next >= clock.end()) {
            wake = timing::Wake::Idle;
        }
        self.schedule(wake, window, cx);
        div()
            .id("desktop-lyric-root")
            .size_full()
            .relative()
            .rounded(px(12.))
            .overflow_hidden()
            .font(crate::theme::app_font(cx))
            .text_color(rgb(0xffffff))
            .bg(crate::controls::tint(0, hover * 0.5))
            .when(!self.style.locked, |el| el.cursor(CursorStyle::ClosedHand))
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if !cfg!(target_os = "windows") && !this.style.locked {
                    this.hovered = *hovered;
                    cx.notify();
                }
            }))
            .when(!self.style.locked, |el| {
                el.child(div().absolute().size_full().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.drag = native::begin_drag(window, native::DragKind::Move);
                        cx.stop_propagation();
                    }),
                ))
            })
            .child(self.drag_events(cx))
            .child(self.toolbar(hover, window, cx))
            .child(stage)
            .when(!self.style.locked, |el| {
                el.children([true, false].map(|left| {
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(px(8.))
                        .when(left, |el| el.left_0())
                        .when(!left, |el| el.right_0())
                        .cursor(CursorStyle::ResizeLeftRight)
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.drag = native::begin_drag(
                                    window,
                                    if left {
                                        native::DragKind::Left
                                    } else {
                                        native::DragKind::Right
                                    },
                                );
                            }),
                        )
                }))
            })
    }
}
