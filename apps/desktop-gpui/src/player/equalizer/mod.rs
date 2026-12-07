//! Shared EQ dialog: transient gesture overlays, explicit commits, confirmed service state.
mod data;
mod view;
use crate::{
    latest_request::LatestRequest,
    modal::FocusRestore,
    service_adapter::Client,
    service_config::ServiceConfig,
    value_slider::{NumericSlider, NumericSliderEvent},
};
use data::{Curve, Edit, Gesture, Settings};
use gpui_kit::*;
use std::sync::Arc;
use sumi_application::{audio_settings::AudioSettingsSnapshot, config::EngineSettingsUpdate};

pub(super) struct EqualizerDialog {
    client: Arc<Client>,
    open: bool,
    dismissed: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    service_config: Option<Entity<ServiceConfig<Settings>>>,
    observation: Option<Subscription>,
    snapshot: Option<AudioSettingsSnapshot>,
    curve: Curve,
    error: Option<crate::i18n::Message>,
    sliders: Vec<Entity<NumericSlider>>,
    gesture: Option<Gesture>,
    lane: LatestRequest<Edit>,
    terminal: bool,
    work: Option<Task<()>>,
    _events: Vec<Subscription>,
    _visibility: Vec<Subscription>,
}
impl EqualizerDialog {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut events = Vec::new();
        let sliders = view::labels()
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                let slider =
                    cx.new(|cx| NumericSlider::new((0.5 / data::limit(index)) as f32, label, cx));
                events.push(
                    cx.subscribe(&slider, move |this, _, event, cx| match event {
                        NumericSliderEvent::Change(ratio) => this.preview(index, *ratio, cx),
                        NumericSliderEvent::Release(ratio) => this.release(index, *ratio, cx),
                        NumericSliderEvent::Cancel => this.cancel_gesture(cx),
                    }),
                );
                slider
            })
            .collect();
        let visibility = crate::visibility::observe(window, cx, |this, visible, cx| {
            if this.open {
                this.stop_reading();
                if visible {
                    this.subscribe(cx);
                } else {
                    this.cancel_gesture(cx);
                }
                for slider in &this.sliders {
                    slider.update(cx, |slider, cx| slider.set_active(visible, cx));
                }
            }
        });
        Self {
            client,
            open: false,
            dismissed: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            service_config: None,
            observation: None,
            snapshot: None,
            curve: Curve::default(),
            error: None,
            sliders,
            gesture: None,
            lane: LatestRequest::default(),
            terminal: false,
            work: None,
            _events: events,
            _visibility: visibility,
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.open = true;
        self.dismissed = false;
        self.restore.capture(window, cx);
        self.focus.focus(window, cx);
        for slider in &self.sliders {
            slider.update(cx, |slider, cx| slider.set_active(true, cx));
        }
        self.subscribe(cx);
        cx.notify();
    }
    fn subscribe(&mut self, cx: &mut Context<Self>) {
        let service_config = cx.new(|_| ServiceConfig::<Settings>::new(self.client.clone()));
        self.observation = Some(cx.observe(&service_config, |this, service_config, cx| {
            let service_config = service_config.read(cx);
            if let Some(value) = service_config.value() {
                this.accept(value.0.clone());
            }
            if let Some(error) = service_config.error() {
                this.error = Some(error.clone());
            }
            cx.notify();
        }));
        service_config.update(cx, |service_config, cx| service_config.refresh(cx));
        self.service_config = Some(service_config);
    }
    fn stop_reading(&mut self) {
        self.observation = None;
        self.service_config = None;
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.cancel_gesture(cx);
        for slider in &self.sliders {
            slider.update(cx, |slider, cx| slider.set_active(false, cx));
        }
        self.stop_reading();
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        self.dismissed = true;
        cx.notify();
    }
    fn accept(&mut self, snapshot: AudioSettingsSnapshot) {
        if self
            .snapshot
            .as_ref()
            .is_some_and(|old| old.state_revision > snapshot.state_revision)
        {
            if self.gesture.is_none()
                && !self.terminal
                && let Some(latest) = &self.snapshot
            {
                self.curve = Curve::from_settings(latest);
            }
            return;
        }
        if self.gesture.is_none() && !self.terminal {
            self.curve = Curve::from_settings(&snapshot);
        }
        self.snapshot = Some(snapshot);
    }
    fn ready(&self) -> bool {
        self.open && !self.terminal && self.snapshot.is_some()
    }
    fn preview(&mut self, index: usize, ratio: f32, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(snapshot) = self.snapshot.as_ref().filter(|s| s.desired.eq_enabled) else {
            return;
        };
        let revision = snapshot.revision;
        self.curve.set(index, ratio);
        let gesture = self.gesture.get_or_insert_with(|| Gesture::new(revision));
        gesture.seq += 1;
        let edit = Edit::Preview {
            session: gesture.session.clone(),
            seq: gesture.seq,
            curve: self.curve,
        };
        self.error = None;
        self.enqueue(edit, cx);
    }
    fn release(&mut self, index: usize, ratio: f32, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(snapshot) = self.snapshot.as_ref().filter(|s| s.desired.eq_enabled) else {
            return;
        };
        let revision = snapshot.revision;
        self.curve.set(index, ratio);
        let gesture = self.gesture.take();
        let revision = gesture.as_ref().map_or(revision, |g| g.revision);
        self.enqueue(
            Edit::Commit {
                revision,
                session: gesture.map(|g| g.session),
                patch: Box::new(self.curve.patch()),
            },
            cx,
        );
    }
    fn change(&mut self, patch: EngineSettingsUpdate, cx: &mut Context<Self>) {
        if !self.ready() || self.gesture.is_some() {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let revision = snapshot.revision;
        self.error = None;
        self.enqueue(
            Edit::Commit {
                revision,
                session: None,
                patch: Box::new(patch),
            },
            cx,
        );
    }
    fn cancel_gesture(&mut self, cx: &mut Context<Self>) {
        if let Some(gesture) = self.gesture.take() {
            self.enqueue(Edit::Cancel(gesture.session), cx);
        }
    }
    fn enqueue(&mut self, edit: Edit, cx: &mut Context<Self>) {
        if edit.is_terminal() {
            self.terminal = true;
        }
        self.lane.replace(edit);
        self.pump(cx);
        cx.notify();
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, edit)) = self.lane.start() else {
            return;
        };
        let terminal = edit.is_terminal();
        let services = self.client.services.clone();
        let work = cx
            .background_executor()
            .spawn(async move { edit.run(services).await });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                let current = this.lane.finish(generation);
                if current {
                    if terminal {
                        this.terminal = false;
                    }
                    match result {
                        Ok(reply) => {
                            this.accept(reply.snapshot);
                            if let Some(error) = reply.error {
                                this.error = Some(error);
                            } else if !reply.accepted && !terminal {
                                // Expired sessions are tombstoned by the service. Renew once
                                // with a new identity and keep the current local drag value.
                                if let Some(old) = this.gesture.take() {
                                    if !old.renewed {
                                        let revision = this
                                            .snapshot
                                            .as_ref()
                                            .map_or(old.revision, |s| s.revision);
                                        let mut next = Gesture::new(revision);
                                        next.renewed = true;
                                        next.seq = 1;
                                        let edit = Edit::Preview {
                                            session: next.session.clone(),
                                            seq: 1,
                                            curve: this.curve,
                                        };
                                        this.gesture = Some(next);
                                        this.lane.replace(edit);
                                    } else {
                                        this.error = Some(
                                            crate::tr!("player.the_preview_expired_drag_again")
                                                .into(),
                                        );
                                        this.terminal = true;
                                        this.lane.replace(Edit::Cancel(old.session));
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            this.error = Some(crate::i18n::error(&error));
                            if let Some(gesture) = this.gesture.take() {
                                this.terminal = true;
                                this.lane.replace(Edit::Cancel(gesture.session));
                            } else if let Some(snapshot) = &this.snapshot {
                                this.curve = Curve::from_settings(snapshot);
                            }
                        }
                    }
                }
                this.pump(cx);
                cx.notify();
            });
        }));
    }
}
