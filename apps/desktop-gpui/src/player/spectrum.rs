//! Bounded display-rate projection of the shared, demand-driven FFT frames.
use super::*;
use sumi_application::{
    application::playback::monitor::PlaybackMonitor,
    player::{SPECTRUM_BINS as BINS, SpectrumFrame},
};
const HEIGHT: f32 = 80.;
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);

#[derive(Clone, Copy, Default, PartialEq)]
struct Presentation {
    shown: bool,
    playing: bool,
    immersive: bool,
    ink: u32,
}

pub(super) struct Spectrum {
    monitor: Option<PlaybackMonitor>,
    presentation: Presentation,
    visible: bool,
    running: bool,
    wake: Option<Task<()>>,
    signal: Signal,
    bass: f32,
    _visibility: Vec<Subscription>,
    _preferences: Subscription,
}

impl Spectrum {
    pub fn new(client: &Client, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            monitor: client.services.playback().monitor().ok(),
            presentation: Presentation::default(),
            visible: crate::visibility::is_visible(window, cx),
            running: false,
            wake: None,
            signal: Signal::default(),
            bass: 0.,
            _visibility: crate::visibility::observe(window, cx, |this, visible, cx| {
                this.visible = visible;
                this.refresh(cx);
            }),
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::Spectrum,
                cx,
                |this, cx| {
                    this.refresh(cx);
                    cx.notify();
                },
            ),
        }
    }

    pub fn configure(
        &mut self,
        shown: bool,
        playing: bool,
        immersive: bool,
        ink: u32,
        cx: &mut Context<Self>,
    ) {
        let next = Presentation {
            shown,
            playing,
            immersive,
            ink,
        };
        if self.presentation != next {
            self.presentation = next;
            self.refresh(cx);
            cx.notify();
        }
    }

    fn spectrum_visible(&self, preferences: &crate::preferences::Preferences) -> bool {
        self.presentation.shown
            && self.visible
            && preferences.spectrum_enabled
            && !preferences.reduce_motion
    }

    pub(super) fn bass(&self) -> f32 {
        self.bass
    }

    fn beat_enabled(&self, preferences: &crate::preferences::Preferences) -> bool {
        use crate::preferences::{FluidRenderer, PlayerBackground};
        self.presentation.shown
            && self.visible
            && self.presentation.playing
            && !preferences.reduce_motion
            && preferences.player_background == PlayerBackground::Fluid
            && preferences.fluid_background.renderer == FluidRenderer::Mesh
            && preferences.fluid_background.beat
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let p = cx.global::<crate::preferences::Preferences>();
        let shown = self.spectrum_visible(p);
        if !shown {
            self.signal = Signal::default();
        }
        let beat = self.beat_enabled(p);
        if !beat {
            self.bass = 0.;
        }
        let running = (shown && self.presentation.playing || beat) && self.monitor.is_some();
        if running == self.running {
            return;
        }
        self.running = running;
        self.wake = None;
        self.signal.frame = None;
        self.signal.last_step = None;
        if running {
            self.wake = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(FRAME).await;
                    if this.update(cx, |this, cx| this.tick(cx)).ok() != Some(true) {
                        break;
                    }
                }
            }));
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.running {
            return false;
        }
        let Some(telemetry) = self.monitor.as_ref().and_then(|m| m.read(true).ok()) else {
            self.running = false;
            cx.notify();
            return false;
        };
        crate::render_probe::record(crate::render_probe::SPECTRUM_READ);
        let prefs = cx.global::<crate::preferences::Preferences>();
        let shown = self.spectrum_visible(prefs);
        if let Some(frame) = telemetry.spectrum {
            if self.beat_enabled(prefs) {
                self.bass = smooth(self.bass, bass_level(&frame), FRAME.as_secs_f32());
            }
            if shown {
                self.signal.step(frame, Instant::now());
            }
        }
        if shown {
            cx.notify();
        }
        true
    }
}

impl Render for Spectrum {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<crate::preferences::Preferences>();
        let shown = self.spectrum_visible(p);
        let width = p.spectrum_bar_width as f32;
        let reverse = p.spectrum_reverse;
        let opacity = if shown {
            motion::transition(
                "spectrum-opacity",
                if self.presentation.playing && self.presentation.immersive {
                    0.65
                } else {
                    0.15
                },
                crate::controls::standard(300),
                window,
                cx,
            )
        } else {
            0.15
        };
        div().size_full().when(shown, |el| {
            el.child(Bars {
                view: cx.entity(),
                width,
                reverse,
                ink: self.presentation.ink,
                opacity,
            })
        })
    }
}

#[derive(Clone)]
struct ChannelSignal {
    previous: [f32; BINS],
    current: [f32; BINS],
    display: [f32; BINS],
}

impl Default for ChannelSignal {
    fn default() -> Self {
        Self {
            previous: [0.; BINS],
            current: [0.; BINS],
            display: [0.; BINS],
        }
    }
}

impl ChannelSignal {
    fn receive(&mut self, bins: &[f32]) {
        self.previous = self.current;
        for (value, &source) in self.current.iter_mut().zip(bins) {
            *value = level(source);
        }
    }

    fn advance(&mut self, len: usize, mix: f32, dt: f32) {
        for i in 0..len {
            let target = self.previous[i] + (self.current[i] - self.previous[i]) * mix;
            self.display[i] = smooth(self.display[i], target, dt);
        }
    }
}

struct Signal {
    frame: Option<Arc<SpectrumFrame>>,
    channels: [ChannelSignal; 2],
    range: std::ops::Range<usize>,
    arrived: Option<Instant>,
    last_step: Option<Instant>,
    interval: f32,
}
impl Default for Signal {
    fn default() -> Self {
        Self {
            frame: None,
            channels: Default::default(),
            range: 0..0,
            arrived: None,
            last_step: None,
            interval: 0.05,
        }
    }
}
impl Signal {
    fn step(&mut self, frame: Arc<SpectrumFrame>, now: Instant) {
        if self
            .frame
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, &frame))
        {
            let range = frequency_range(BINS, frame.sample_rate);
            if self.range != range {
                self.channels = Default::default();
                self.range = range.clone();
            }
            self.channels[0].receive(&frame.left[range.clone()]);
            self.channels[1].receive(&frame.right[range]);
            if let Some(arrived) = self.arrived {
                self.interval = now.duration_since(arrived).as_secs_f32().clamp(0.01, 0.1);
            }
            self.arrived = Some(now);
            self.frame = Some(frame);
        }
        let dt = self.last_step.map_or(FRAME.as_secs_f32(), |last| {
            now.duration_since(last).as_secs_f32()
        });
        self.last_step = Some(now);
        let mix = self.arrived.map_or(1., |arrived| {
            (now.duration_since(arrived).as_secs_f32() / self.interval).min(1.)
        });
        for channel in &mut self.channels {
            channel.advance(self.range.len(), mix, dt);
        }
    }

    fn bar(&self, bar: usize, count: usize, reverse: bool) -> f32 {
        let len = self.range.len();
        if len == 0 || count == 0 {
            return 0.;
        }
        // Reverse the whole strip as in the reference, including channel order.
        let bar = if reverse { count - 1 - bar } else { bar };
        let split = count / 2;
        let (channel, bar, count) = if bar < split {
            (0, bar, split)
        } else {
            (1, bar - split, count - split)
        };
        // Smooth within each half so a silent output channel stays silent.
        let start_bin = bar * len / count;
        let start = start_bin.saturating_sub(1);
        let end = (((bar + 1) * len / count).max(start_bin + 1) + 1).min(len);
        let displayed = &self.channels[channel].display[..len];
        let window = if channel == 0 {
            &displayed[len - end..len - start]
        } else {
            &displayed[start..end]
        };
        window.iter().sum::<f32>() / window.len() as f32
    }
}

fn frequency_range(bins: usize, rate: u32) -> std::ops::Range<usize> {
    let range = log_bins(bins, rate, 80., 2000.);
    (range.start + 8).min(range.end)..range.end
}

fn log_bins(bins: usize, rate: u32, min: f32, max: f32) -> std::ops::Range<usize> {
    if bins == 0 || rate as f32 <= 2. * min {
        return 0..0;
    }
    let ratio = (rate as f32 / 40.).ln();
    let index = |hz: f32| (((hz / 20.).ln() / ratio) * bins as f32).floor() as usize;
    index(min).min(bins)..(index(max) + 1).min(bins)
}

fn bass_level(frame: &SpectrumFrame) -> f32 {
    let range = log_bins(BINS, frame.sample_rate, 40., 160.);
    frame.left[range.clone()]
        .iter()
        .zip(&frame.right[range])
        .map(|(&left, &right)| level((left + right) * 0.5))
        .fold(0., f32::max)
}
fn level(value: f32) -> f32 {
    if value.is_finite() {
        ((value * 90. - 30.) / 60.).clamp(0., 1.)
    } else {
        0.
    }
}
fn smooth(value: f32, target: f32, dt: f32) -> f32 {
    let tau = if target > value { 0.033 } else { 0.130 };
    value + (target - value) * (1. - (-dt / tau).exp())
}
fn bar_count(width: f32, bar_width: f32) -> usize {
    (width.min(1920.) / (bar_width + 3.)).floor().max(0.) as usize
}
fn edge_alpha(position: f32) -> f32 {
    let edge = position.min(1. - position).max(0.);
    if edge < 0.05 {
        edge * 12.
    } else {
        (0.6 + (edge - 0.05) * (0.4 / 0.07)).min(1.)
    }
}

struct Bars {
    view: Entity<Spectrum>,
    width: f32,
    reverse: bool,
    ink: u32,
    opacity: f32,
}
impl IntoElement for Bars {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for Bars {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: size(relative(1.).into(), relative(1.).into()),
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        crate::render_probe::record(crate::render_probe::SPECTRUM);
        let signal = &self.view.read(cx).signal;
        let width = f32::from(bounds.size.width).min(1920.);
        let count = bar_count(width, self.width);
        let offset = (f32::from(bounds.size.width) - width) / 2.;
        for bar in 0..count {
            let height = signal.bar(bar, count, self.reverse) * HEIGHT;
            if height <= 0.5 {
                continue;
            }
            let x = bar as f32 * (self.width + 3.);
            let alpha = self.opacity * edge_alpha((x + self.width / 2.) / width);
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(bounds.left() + px(offset + x), bounds.bottom() - px(height)),
                        size(px(self.width), px(height)),
                    ),
                    tint(self.ink, alpha),
                )
                .corner_radii(px(2.)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Arc, BINS, ChannelSignal, Duration, Instant, Signal, SpectrumFrame, bar_count, edge_alpha,
        frequency_range, level, smooth,
    };
    #[test]
    fn reference_geometry_levels_and_frequency_window() {
        assert_eq!(bar_count(1280., 4.), 182);
        assert_eq!(bar_count(4000., 1.), 480);
        assert_eq!(bar_count(1920., 12.), 128);
        assert_eq!(frequency_range(256, 48000), 58..167);
        assert_eq!(frequency_range(256, 0), 0..0);
        assert_eq!(level(1. / 3.), 0.);
        assert_eq!(level(1.), 1.);
        assert_eq!(level(f32::NAN), 0.);
        assert_eq!(edge_alpha(0.), 0.);
        assert!((edge_alpha(0.05) - 0.6).abs() < 1e-6);
        assert_eq!(edge_alpha(0.5), 1.);
    }
    #[test]
    fn band_window_is_bounded_to_the_fixed_signal() {
        let range = frequency_range(512, 48000);
        assert!(range.len() <= BINS);
        assert!(range.end <= 512);
    }

    #[test]
    fn stereo_frame_drives_only_its_half_and_reverse_flips_frequency() {
        let mut signal = Signal::default();
        let now = Instant::now();
        let mut frame = SpectrumFrame {
            sample_rate: 48_000,
            left: [0.0; BINS],
            right: [0.0; BINS],
        };
        let range = frequency_range(BINS, frame.sample_rate);
        frame.left[range.start..range.start + range.len() / 2].fill(1.0);
        let frame = Arc::new(frame);
        signal.step(frame.clone(), now);
        signal.step(frame, now + Duration::from_secs(1));
        for count in [8, 9, 256] {
            assert!(signal.bar(count / 2 - 1, count, false) > 0.9);
            assert_eq!(signal.bar(0, count, false), 0.);
            for bar in count / 2..count {
                assert_eq!(signal.bar(bar, count, false), 0.);
            }
            for bar in 0..count {
                assert_eq!(
                    signal.bar(bar, count, true),
                    signal.bar(count - 1 - bar, count, false)
                );
            }
        }
    }
    #[test]
    fn oversampled_bars_include_both_neighbors_like_the_reference() {
        let channel = ChannelSignal {
            display: std::array::from_fn(|i| i as f32 / 2.),
            ..ChannelSignal::default()
        };
        let signal = Signal {
            range: 0..3,
            channels: [channel.clone(), channel],
            ..Signal::default()
        };
        assert_eq!(signal.bar(0, 12, false), 0.75);
        assert_eq!(signal.bar(2, 12, false), 0.5);
        for bar in 0..12 {
            assert_eq!(signal.bar(bar, 12, false), signal.bar(11 - bar, 12, false));
        }
    }

    #[test]
    fn smoothing_is_independent_of_display_rate() {
        for (start, target) in [(0., 1.), (1., 0.)] {
            let at = |hz: usize| (0..hz).fold(start, |v, _| smooth(v, target, 1. / hz as f32));
            assert!((at(60) - at(144)).abs() < 1e-5);
        }
        assert!((smooth(0., 1., 1. / 60.) - 0.4).abs() < 0.01);
        assert!((smooth(1., 0., 1. / 60.) - 0.88).abs() < 0.01);
    }
}
