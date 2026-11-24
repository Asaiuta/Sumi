use crate::{
    client::{Client, Command},
    controls::{ActionButton, tint},
    modal::Presentation,
    navigation::{Navigate, Route},
    theme::{circle, colors},
    typography::label,
};
use gpui_kit::{base::Dialog, prelude::FluentBuilder, *};
use std::{sync::Arc, time::Duration};
use sumi_app::application::ncm::recognition::{
    CaptureControl, CaptureSource, RecognitionPhase, RecognitionResult,
};

const CAPTURE_SUPPORTED: bool = cfg!(windows);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ViewState {
    #[default]
    Idle,
    Capturing,
    Fingerprinting,
    Matching,
    Result,
    Empty,
    Error,
}

pub(crate) struct RecognitionDialog {
    client: Arc<Client>,
    open: bool,
    source: CaptureSource,
    state: ViewState,
    level: f32,
    result: Option<RecognitionResult>,
    error: Option<crate::i18n::Message>,
    control: Option<CaptureControl>,
    work: Option<Task<()>>,
    generation: u64,
    focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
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
            result: None,
            error: None,
            control: None,
            work: None,
            generation: 0,
            focus: cx.focus_handle(),
            restore_focus: None,
        }
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.open = true;
        self.source = CaptureSource::System;
        self.state = ViewState::Idle;
        self.level = 0.0;
        self.result = None;
        self.error = None;
        self.restore_focus = window.focused(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.open = false;
        self.cancel_work();
        if let Some(focus) = self.restore_focus.take() {
            focus.focus(window, cx);
        }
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
        self.result = None;
        self.error = None;
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !self.open || self.work.is_some() || !CAPTURE_SUPPORTED {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.state = ViewState::Capturing;
        self.level = 0.0;
        self.result = None;
        self.error = None;

        let app = self.client.services.clone();
        let session = match app.ncm().begin_recognition_capture(self.source) {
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
                    if this.open && this.generation == generation {
                        this.level = level;
                        this.state = view_state(current);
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
            let _ = this.update(cx, |this, cx| {
                if this.open && this.generation == generation {
                    this.state = ViewState::Fingerprinting;
                    this.level = 0.0;
                    cx.notify();
                }
            });

            let ticket = match app.ncm().recognize(samples, control.clone()) {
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
                let state = view_state(control.phase());
                let _ = this.update(cx, |this, cx| {
                    if this.open && this.generation == generation && this.state != state {
                        this.state = state;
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
        if !self.open || self.generation != generation {
            return;
        }
        self.control = None;
        self.work = None;
        self.level = 0.0;
        match result {
            Ok(mut results) => {
                self.result = results.pop();
                self.state = if self.result.is_some() {
                    ViewState::Result
                } else {
                    ViewState::Empty
                };
                self.error = None;
            }
            Err(error) => self.fail(error, cx),
        }
        cx.notify();
    }

    fn fail(&mut self, error: crate::i18n::Message, cx: &mut Context<Self>) {
        self.control = None;
        self.work = None;
        self.state = ViewState::Error;
        self.level = 0.0;
        self.error = Some(error);
        cx.notify();
    }

    fn source_control(&self, cx: &mut Context<Self>) -> Div {
        let palette = colors(cx);
        let sources = [
            (CaptureSource::System, crate::tr!("shell.system_audio")),
            (CaptureSource::Microphone, crate::tr!("shell.microphone")),
        ];
        let mut control = div().flex().items_center().gap(px(8.)).child(
            div()
                .text_size(px(12.))
                .text_color(tint(palette.ink, 0.55))
                .child(label(crate::tr!("shell.audio_source"))),
        );
        for (source, name) in sources {
            let selected = self.source == source;
            control = control.child(
                div()
                    .id(format!("recognition-source-{}", source_label(source)))
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .bg(tint(palette.ink, if selected { 0.12 } else { 0.04 }))
                    .text_size(px(12.))
                    .text_color(tint(palette.ink, if selected { 0.95 } else { 0.6 }))
                    .child(label(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.work.is_none() {
                            this.source = source;
                            cx.notify();
                        }
                    })),
            );
        }
        control
    }

    fn idle_or_busy(&self, cx: &mut Context<Self>) -> Div {
        let palette = colors(cx);
        let busy = matches!(
            self.state,
            ViewState::Capturing | ViewState::Fingerprinting | ViewState::Matching
        );
        let status = match self.state {
            ViewState::Capturing => crate::tr!("shell.listening"),
            ViewState::Fingerprinting => crate::tr!("shell.creating_fingerprint"),
            ViewState::Matching => crate::tr!("shell.matching_music"),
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
            let level = self
                .level
                .clamp(0.0, 1.0)
                .powf(0.35)
                .mul_add(1.6, 0.0)
                .min(1.0);
            let bars = (0..14).map(|index| {
                let distance = (index as f32 - 6.5).abs() / 7.0;
                let height = (level * (1.0 - distance * 0.55)).max(0.14);
                div()
                    .w(px(4.))
                    .h(px(40. * height))
                    .rounded_full()
                    .bg(rgb(palette.accent))
            });
            div()
                .size(px(80.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .children(bars)
        } else {
            div()
                .size(px(80.))
                .rounded_full()
                .bg(tint(palette.accent, 0.12))
                .text_color(rgb(palette.accent))
                .flex()
                .items_center()
                .justify_center()
                .child(svg().path("icons/next/audio-lines.svg").size(px(36.)))
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(meter)
            .child(
                div()
                    .h(px(48.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label(status))
                    .child(
                        div()
                            .mt(px(4.))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(tint(palette.ink, 0.55))
                            .child(label(hint)),
                    ),
            )
            .when(self.state == ViewState::Idle && CAPTURE_SUPPORTED, |view| {
                view.child(self.source_control(cx).mt(px(4.)))
            })
    }

    fn result_body(
        &self,
        result: &RecognitionResult,
        window: &Window,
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
            .px(px(20.))
            .child(
                div()
                    .w_full()
                    .min_h(px(64.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(6.))
                    .bg(tint(palette.ink, 0.04))
                    .px(px(10.))
                    .child(match cover {
                        Some(image) => img(image).size(px(48.)).rounded(px(5.)).into_any_element(),
                        None => div()
                            .size(px(48.))
                            .rounded(px(5.))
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
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label(result.title.clone())),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(tint(palette.ink, 0.55))
                                    .child(label(result.artist.clone())),
                            ),
                    )
                    .child(
                        circle(
                            "recognition-search-result",
                            "assets.search",
                            32.,
                            palette.ink,
                        )
                        .glyph(15.)
                        .on_click(cx.listener({
                            let query = format!("{} {}", result.title, result.artist);
                            move |this, _, window, cx| {
                                this.close(window, cx);
                                cx.emit(Navigate(Route::Search(
                                    query.clone(),
                                    crate::ncm::Kind::Song,
                                )));
                            }
                        }))
                        .into_any_element(),
                    )
                    .child(
                        circle("recognition-play-result", "assets.play", 32., palette.ink)
                            .glyph(15.)
                            .disabled(result.song_id.is_none())
                            .on_click(cx.listener({
                                let song_id = result.song_id;
                                move |this, _, _, _| {
                                    if let Some(song_id) = song_id {
                                        this.client.send(Command::PlayOnline(song_id));
                                    }
                                }
                            }))
                            .into_any_element(),
                    ),
            )
    }

    fn status_body(&self, message: &str, cx: &mut Context<Self>) -> Div {
        let palette = colors(cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .px(px(24.))
            .text_color(tint(palette.ink, 0.65))
            .child(label(message))
    }
}

fn view_state(phase: RecognitionPhase) -> ViewState {
    match phase {
        RecognitionPhase::Capturing => ViewState::Capturing,
        RecognitionPhase::Fingerprinting => ViewState::Fingerprinting,
        RecognitionPhase::Matching => ViewState::Matching,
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
        let presentation = Presentation::sample("song-recognition", self.open, window, cx);
        if !presentation.visible {
            return div().absolute();
        }
        let view = cx.entity().downgrade();
        let open = self.open;
        let title = crate::tr!("assets.music_recognition");
        let body = match (self.state, self.result.as_ref()) {
            (
                ViewState::Idle
                | ViewState::Capturing
                | ViewState::Fingerprinting
                | ViewState::Matching,
                _,
            ) => self.idle_or_busy(cx),
            (ViewState::Result, Some(result)) => self.result_body(result, window, cx),
            (ViewState::Empty, _) => self.status_body(
                crate::tr!("shell.no_song_identified_move_closer_to_the_sound_source_and_retry"),
                cx,
            ),
            (ViewState::Error, _) => self.status_body(
                &self
                    .error
                    .clone()
                    .unwrap_or(crate::tm!("shell.recognition_failed_please_try_again"))
                    .to_string(),
                cx,
            ),
            _ => self.status_body(crate::tr!("shell.recognition_failed_please_try_again"), cx),
        };
        let footer = match self.state {
            ViewState::Idle => div().child(
                ActionButton::labeled(
                    "recognition-start",
                    crate::tr!("shell.start_recognition"),
                    "assets.music_recognition",
                    44.,
                )
                .primary()
                .disabled(!CAPTURE_SUPPORTED)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
            ),
            ViewState::Capturing | ViewState::Fingerprinting | ViewState::Matching => div().child(
                ActionButton::labeled(
                    "recognition-cancel",
                    crate::tr!("account.cancel"),
                    "account.cancel",
                    44.,
                )
                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            ),
            ViewState::Result | ViewState::Empty => div().child(
                ActionButton::labeled(
                    "recognition-back",
                    crate::tr!("shell.back"),
                    "shell.back",
                    44.,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.state = ViewState::Idle;
                    this.result = None;
                    this.error = None;
                    cx.notify();
                    this.focus.focus(window, cx);
                })),
            ),
            ViewState::Error => div().child(
                ActionButton::labeled(
                    "recognition-retry",
                    crate::tr!("cloud.retry"),
                    "cloud.retry",
                    44.,
                )
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
            ),
        };

        div().absolute().child(
            Dialog::new(cx)
                .focus_handle(self.focus.clone())
                .layer(2, true)
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .backdrop(presentation.backdrop())
                .popup(
                    presentation
                        .frame(title, 420., false, window, cx)
                        .h(px(360.))
                        .max_h(window.viewport_size().height * 0.84)
                        .child(body)
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(20.))
                                .pt(px(10.))
                                .pb(px(16.))
                                .child(footer),
                        ),
                ),
        )
    }
}
