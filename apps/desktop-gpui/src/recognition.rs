use crate::assets::Icon;
use crate::{
    controls::{ActionButton, tint},
    modal::{FocusRestore, Presentation},
    navigation::{Navigate, Route},
    service_adapter::Client,
    theme::{circle, colors},
    typography::label,
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::{sync::Arc, time::Duration};
use sumi_application::application::recognition::{
    CaptureControl, CaptureSource, RecognitionPhase, RecognitionResult,
};

const CAPTURE_SUPPORTED: bool = cfg!(windows);

#[derive(Debug, Default)]
enum ViewState {
    #[default]
    Idle,
    Busy(RecognitionPhase),
    Result(RecognitionResult),
    Empty,
    Error(crate::i18n::Message),
}

impl ViewState {
    fn is_busy(&self) -> bool {
        matches!(self, Self::Busy(_))
    }

    fn has_phase(&self, phase: RecognitionPhase) -> bool {
        matches!(self, Self::Busy(current) if *current == phase)
    }
}

pub(crate) struct RecognitionDialog {
    client: Arc<Client>,
    open: bool,
    source: CaptureSource,
    state: ViewState,
    level: f32,
    control: Option<CaptureControl>,
    work: Option<Task<()>>,
    generation: u64,
    focus: FocusHandle,
    restore_focus: FocusRestore,
}

impl EventEmitter<Navigate> for RecognitionDialog {}

impl RecognitionDialog {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        Self {
            client,
            open: false,
            source: CaptureSource::System,
            state: ViewState::Idle,
            level: 0.0,
            control: None,
            work: None,
            generation: 0,
            focus: cx.focus_handle(),
            restore_focus: FocusRestore::default(),
        }
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.cancel_work();
        self.open = true;
        self.source = CaptureSource::System;
        self.state = ViewState::Idle;
        self.level = 0.0;
        self.restore_focus.capture(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.open = false;
        self.cancel_work();
        self.restore_focus
            .restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }

    fn cancel_work(&mut self) {
        if let Some(control) = self.control.take() {
            control.cancel();
        }
        self.work = None;
        self.level = 0.0;
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.cancel_work();
        self.state = ViewState::Idle;
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !self.open || self.state.is_busy() || !CAPTURE_SUPPORTED {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.state = ViewState::Busy(RecognitionPhase::Capturing);
        self.level = 0.0;

        let app = self.client.services.clone();
        let session = match app.recognition().begin_capture(self.source) {
            Ok(session) => session,
            Err(error) => {
                self.fail(crate::i18n::error(&error), cx);
                return;
            }
        };
        let control = session.control;
        self.control = Some(control.clone());
        let capture = cx
            .background_executor()
            .spawn(async move { session.ticket.result().await });
        self.work = Some(cx.spawn(async move |this, cx| {
            while !capture.is_ready() {
                let level = control.level();
                let current = control.phase();
                let _ = this.update(cx, |this, cx| {
                    if this.generation == generation {
                        this.level = level;
                        this.state = ViewState::Busy(current);
                        cx.notify();
                    }
                });
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
            }

            let samples = match capture.await {
                Ok(samples) => samples,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.finish(generation, Err(crate::i18n::error(&error)), cx);
                    });
                    return;
                }
            };
            let current = this
                .update(cx, |this, cx| {
                    if this.generation != generation {
                        return false;
                    }
                    this.state = ViewState::Busy(RecognitionPhase::Fingerprinting);
                    this.level = 0.0;
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !current {
                return;
            }

            let ticket = match app.recognition().recognize(samples, control.clone()) {
                Ok(ticket) => ticket,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.finish(generation, Err(crate::i18n::error(&error)), cx);
                    });
                    return;
                }
            };
            let recognition = cx
                .background_executor()
                .spawn(async move { ticket.result().await });
            while !recognition.is_ready() {
                let phase = control.phase();
                let _ = this.update(cx, |this, cx| {
                    if this.generation == generation && !this.state.has_phase(phase) {
                        this.state = ViewState::Busy(phase);
                        cx.notify();
                    }
                });
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let result = recognition
                .await
                .map_err(|error| crate::i18n::error(&error));
            let _ = this.update(cx, |this, cx| this.finish(generation, result, cx));
        }));
        cx.notify();
    }

    fn finish(
        &mut self,
        generation: u64,
        result: Result<Vec<RecognitionResult>, crate::i18n::Message>,
        cx: &mut Context<Self>,
    ) {
        if self.generation != generation {
            return;
        }
        self.control = None;
        self.work = None;
        self.level = 0.0;
        match result {
            Ok(mut results) => {
                self.state = results.pop().map_or(ViewState::Empty, ViewState::Result);
            }
            Err(error) => self.fail(error, cx),
        }
        cx.notify();
    }

    fn fail(&mut self, error: crate::i18n::Message, cx: &mut Context<Self>) {
        self.control = None;
        self.work = None;
        self.state = ViewState::Error(error);
        self.level = 0.0;
        cx.notify();
    }

    fn source_control(&self, p: &Presentation, cx: &mut Context<Self>) -> Div {
        let palette = colors(cx);
        let sources = [
            (CaptureSource::System, crate::tr!("shell.system_audio")),
            (CaptureSource::Microphone, crate::tr!("shell.microphone")),
        ];
        let mut control = div().flex().items_center().gap(p.unit(8.)).child(
            div()
                .text_size(p.unit(12.))
                .text_color(tint(palette.ink, 0.55))
                .child(label(crate::tr!("shell.audio_source"))),
        );
        for (source, name) in sources {
            let selected = self.source == source;
            control = control.child(
                div()
                    .id(format!("recognition-source-{}", source_label(source)))
                    .h(p.unit(30.))
                    .px(p.unit(10.))
                    .rounded(p.unit(5.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .bg(tint(palette.ink, if selected { 0.12 } else { 0.04 }))
                    .text_size(p.unit(12.))
                    .text_color(tint(palette.ink, if selected { 0.95 } else { 0.6 }))
                    .child(label(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.state.is_busy() {
                            this.source = source;
                            cx.notify();
                        }
                    })),
            );
        }
        control
    }

    fn idle_or_busy(&self, p: &Presentation, cx: &mut Context<Self>) -> Div {
        let palette = colors(cx);
        let busy = self.state.is_busy();
        let status = match &self.state {
            ViewState::Busy(RecognitionPhase::Capturing) => crate::tr!("shell.listening"),
            ViewState::Busy(RecognitionPhase::Fingerprinting) => {
                crate::tr!("shell.creating_fingerprint")
            }
            ViewState::Busy(RecognitionPhase::Matching) => crate::tr!("shell.matching_music"),
            _ => crate::tr!("shell.identify_the_music_currently_playing"),
        };
        let hint = if !CAPTURE_SUPPORTED {
            crate::tr!("shell.system_audio_capture_is_unavailable_on_this_platform")
        } else if !busy {
            match self.source {
                CaptureSource::System => crate::tr!(
                    "shell.a_short_sample_of_system_audio_will_be_captured_for_recognitio"
                ),
                CaptureSource::Microphone => crate::tr!(
                    "shell.move_closer_to_the_source_and_keep_the_room_quiet_for_better_r"
                ),
            }
        } else {
            match self.source {
                CaptureSource::System => crate::tr!("shell.system_audio"),
                CaptureSource::Microphone => crate::tr!("shell.microphone"),
            }
        };
        let meter = if busy {
            let level = (self.level.clamp(0.0, 1.0).powf(0.35) * 1.6).min(1.0);
            let bars = (0..14).map(|index| {
                let distance = (index as f32 - 6.5).abs() / 7.0;
                let height = (level * (1.0 - distance * 0.55)).max(0.14);
                div()
                    .w(p.unit(4.))
                    .h(p.unit(40. * height))
                    .rounded_full()
                    .bg(rgb(palette.accent))
            });
            div()
                .size(p.unit(80.))
                .flex()
                .items_center()
                .justify_center()
                .gap(p.unit(2.))
                .children(bars)
        } else {
            div()
                .size(p.unit(80.))
                .rounded_full()
                .bg(tint(palette.accent, 0.12))
                .flex()
                .items_center()
                .justify_center()
                .child(crate::assets::icon(
                    Icon::AudioLines,
                    f32::from(p.unit(36.)),
                    palette.accent,
                ))
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(p.unit(12.))
            .child(meter)
            .child(
                div()
                    .h(p.unit(48.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_size(p.unit(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label(status))
                    .child(
                        div()
                            .mt(p.unit(4.))
                            .text_size(p.unit(12.))
                            .line_height(p.unit(18.))
                            .text_color(tint(palette.ink, 0.55))
                            .child(label(hint)),
                    ),
            )
            .when(
                matches!(self.state, ViewState::Idle) && CAPTURE_SUPPORTED,
                |view| view.child(self.source_control(p, cx).mt(p.unit(4.))),
            )
    }

    fn result_body(
        &self,
        result: &RecognitionResult,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = colors(cx);
        let cover = result
            .cover_url
            .as_deref()
            .and_then(|url| self.client.covers.get(url, 48., window));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .justify_center()
            .px(p.unit(20.))
            .child(
                div()
                    .w_full()
                    .min_h(p.unit(64.))
                    .flex()
                    .items_center()
                    .gap(p.unit(12.))
                    .rounded(p.unit(6.))
                    .bg(tint(palette.ink, 0.04))
                    .px(p.unit(10.))
                    .child(match cover {
                        Some(image) => img(image)
                            .size(p.unit(48.))
                            .rounded(p.unit(5.))
                            .into_any_element(),
                        None => div()
                            .size(p.unit(48.))
                            .rounded(p.unit(5.))
                            .bg(tint(palette.ink, 0.08))
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(p.unit(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label(result.title.clone())),
                            )
                            .child(
                                div()
                                    .mt(p.unit(2.))
                                    .truncate()
                                    .text_size(p.unit(12.))
                                    .text_color(tint(palette.ink, 0.55))
                                    .child(label(result.artist.clone())),
                            ),
                    )
                    .child(
                        circle(
                            "recognition-search-result",
                            "assets.search",
                            Icon::Search,
                            32.,
                            palette.ink,
                        )
                        .glyph(15.)
                        .scaled(p.scale)
                        .on_click(cx.listener({
                            let query = format!("{} {}", result.title, result.artist);
                            move |this, _, window, cx| {
                                this.close(window, cx);
                                cx.emit(Navigate(Route::Search(
                                    query.clone(),
                                    crate::ncm::Kind::Song,
                                    sumi_application::application::catalog::Provider::Ncm,
                                )));
                            }
                        }))
                        .into_any_element(),
                    )
                    .child(
                        circle(
                            "recognition-play-result",
                            "assets.play",
                            Icon::Play,
                            32.,
                            palette.ink,
                        )
                        .glyph(15.)
                        .scaled(p.scale)
                        .disabled(result.song_id.is_none())
                        .on_click(cx.listener({
                            let song_id = result.song_id;
                            move |this, _, _, _| {
                                if let Some(song_id) = song_id {
                                    this.client.play_online(song_id);
                                }
                            }
                        }))
                        .into_any_element(),
                    ),
            )
    }

    fn status_body(&self, message: &str, p: &Presentation, cx: &mut Context<Self>) -> Div {
        let palette = colors(cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(p.unit(10.))
            .px(p.unit(24.))
            .text_color(tint(palette.ink, 0.65))
            .child(label(message))
    }
}

fn source_label(source: CaptureSource) -> &'static str {
    match source {
        CaptureSource::System => "system",
        CaptureSource::Microphone => "microphone",
    }
}

impl Render for RecognitionDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("song-recognition", self.open, window, cx);
        if !p.visible {
            return div().absolute();
        }
        let view = cx.entity().downgrade();
        let open = self.open;
        let title = crate::tr!("assets.music_recognition");
        let body = match &self.state {
            ViewState::Idle | ViewState::Busy(_) => self.idle_or_busy(&p, cx),
            ViewState::Result(result) => self.result_body(result, &p, window, cx),
            ViewState::Empty => self.status_body(
                crate::tr!("shell.no_song_identified_move_closer_to_the_sound_source_and_retry"),
                &p,
                cx,
            ),
            ViewState::Error(error) => self.status_body(&error.to_string(), &p, cx),
        };
        let footer = match &self.state {
            ViewState::Idle => div().child(
                ActionButton::labeled(
                    "recognition-start",
                    crate::tr!("shell.start_recognition"),
                    44.,
                )
                .icon(Icon::AudioLines)
                .primary()
                .scaled(p.scale)
                .disabled(!CAPTURE_SUPPORTED)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
            ),
            ViewState::Busy(_) => div().child(
                ActionButton::labeled("recognition-cancel", crate::tr!("account.cancel"), 44.)
                    .icon(Icon::Close)
                    .scaled(p.scale)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            ),
            ViewState::Result(_) | ViewState::Empty => div().child(
                ActionButton::labeled("recognition-back", crate::tr!("shell.back"), 44.)
                    .icon(Icon::ChevronLeft)
                    .scaled(p.scale)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.state = ViewState::Idle;
                        cx.notify();
                        this.focus.focus(window, cx);
                    })),
            ),
            ViewState::Error(_) => div().child(
                ActionButton::labeled("recognition-retry", crate::tr!("cloud.retry"), 44.)
                    .icon(Icon::Refresh)
                    .primary()
                    .scaled(p.scale)
                    .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
            ),
        };

        div().absolute().child(
            p.dialog(cx)
                .focus_handle(self.focus.clone())
                .layer(2, true)
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .popup(
                    p.frame(title, 420., false, window, cx)
                        .h(p.unit(360.))
                        .max_h(p.unit(f32::from(window.viewport_size().height) * 0.84))
                        .child(body)
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(p.unit(20.))
                                .pt(p.unit(10.))
                                .pb(p.unit(16.))
                                .child(footer),
                        ),
                ),
        )
    }
}
