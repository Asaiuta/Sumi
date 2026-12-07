//! Render-count instrumentation for the invalidation-scope acceptance row.
//!
//! One relaxed atomic increment per render, counted per owning surface, so a
//! workload can show *which* subtrees actually rebuilt. Compiled away entirely
//! unless the `native-probe` measurement feature is enabled: normal builds link
//! an empty `record`, so no call site needs its own `cfg`.
//!
//! Indices are part of the probe wire format. Append new surfaces at the end and
//! never renumber an existing entry.

#[cfg(feature = "native-probe")]
#[derive(Clone, Copy)]
pub(crate) struct PresenceMotionSnapshot {
    pub phase: gpui_kit::base::motion::PresencePhase,
    pub progress: f32,
    pub status: gpui_kit::base::motion::MotionStatus,
    pub elapsed: std::time::Duration,
    pub shared: bool,
}

#[cfg(feature = "native-probe")]
mod full_player_motion {
    use super::PresenceMotionSnapshot;
    use gpui_kit::base::motion::{MotionStatus, PresencePhase, PresenceSample};
    use std::{cell::RefCell, time::Instant};

    struct RecordedSample {
        phase: PresencePhase,
        started_at: Instant,
        progress: f32,
        status: MotionStatus,
        shared: bool,
    }

    thread_local! {
        static SAMPLE: RefCell<Option<RecordedSample>> = const { RefCell::new(None) };
    }

    pub(super) fn record(sample: PresenceSample, shared: bool) {
        let now = Instant::now();
        SAMPLE.with(|latest| {
            let mut latest = latest.borrow_mut();
            let started_at = latest.as_ref().map_or(now, |previous| match sample.phase {
                PresencePhase::Entering | PresencePhase::Exiting
                    if sample.phase != previous.phase =>
                {
                    now
                }
                PresencePhase::Present | PresencePhase::Absent
                    if sample.phase != previous.phase
                        && !matches!(
                            previous.phase,
                            PresencePhase::Entering | PresencePhase::Exiting
                        ) =>
                {
                    now
                }
                _ => previous.started_at,
            });
            *latest = Some(RecordedSample {
                phase: sample.phase,
                started_at,
                progress: sample.progress,
                status: sample.status,
                shared,
            });
        });
    }

    pub(super) fn snapshot() -> Option<PresenceMotionSnapshot> {
        SAMPLE.with(|latest| {
            latest
                .borrow()
                .as_ref()
                .map(|sample| PresenceMotionSnapshot {
                    phase: sample.phase,
                    progress: sample.progress,
                    status: sample.status,
                    elapsed: sample.started_at.elapsed(),
                    shared: sample.shared,
                })
        })
    }
}

#[cfg(feature = "native-probe")]
pub fn record_full_player_motion(sample: gpui_kit::base::motion::PresenceSample, shared: bool) {
    full_player_motion::record(sample, shared);
}

#[cfg(not(feature = "native-probe"))]
#[inline(always)]
pub fn record_full_player_motion(_: gpui_kit::base::motion::PresenceSample, _: bool) {}

#[cfg(feature = "native-probe")]
pub fn full_player_motion() -> Option<PresenceMotionSnapshot> {
    full_player_motion::snapshot()
}

#[cfg_attr(not(feature = "native-probe"), allow(dead_code))]
pub const SURFACES: [&str; 32] = [
    "desktop",
    "shell",
    "header",
    "sidebar",
    "library",
    "player",
    "transport",
    "lyric",
    "slider",
    "settings",
    "recent",
    "row",
    "spectrum",
    "spectrum_read",
    "motion_decode",
    "motion_present",
    "palette_sample",
    "detail_cover",
    "daily",
    "daily_heading",
    "downloads",
    "download_progress",
    "liked",
    "cloud",
    "home",
    "home_summary_read",
    "statistics",
    "statistics_read",
    "favorites",
    "collections",
    "media_sources",
    "queue_open",
];

pub const DESKTOP: usize = 0;
pub const SHELL: usize = 1;
pub const HEADER: usize = 2;
pub const SIDEBAR: usize = 3;
pub const LIBRARY: usize = 4;
pub const PLAYER: usize = 5;
pub const TRANSPORT: usize = 6;
pub const LYRIC: usize = 7;
pub const SLIDER: usize = 8;
pub const SETTINGS: usize = 9;
pub const RECENT: usize = 10;
pub const ROW: usize = 11;
pub const SPECTRUM: usize = 12;
pub const SPECTRUM_READ: usize = 13;
pub const MOTION_DECODE: usize = 14;
pub const MOTION_PRESENT: usize = 15;
pub const PALETTE_SAMPLE: usize = 16;
pub const DETAIL_COVER: usize = 17;
pub const DAILY: usize = 18;
pub const DAILY_HEADING: usize = 19;
pub const DOWNLOADS: usize = 20;
pub const DOWNLOAD_PROGRESS: usize = 21;
pub const LIKED: usize = 22;
pub const CLOUD: usize = 23;
pub const HOME: usize = 24;
pub const HOME_SUMMARY_READ: usize = 25;
pub const STATISTICS: usize = 26;
pub const STATISTICS_READ: usize = 27;
pub const FAVORITES: usize = 28;
pub const COLLECTIONS: usize = 29;
pub const MEDIA_SOURCES: usize = 30;
pub const QUEUE_OPEN: usize = 31;

#[cfg(feature = "native-probe")]
mod queue_frames {
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, atomic::AtomicBool};
    use std::time::Instant;

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static LAST_FRAME: Mutex<Option<Instant>> = Mutex::new(None);
    static INTERVALS_US: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();

    // Probe metrics are best-effort; poison must not crash UI rendering.
    fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn enabled() -> bool {
        ENABLED.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(super) fn record_frame() {
        let mut last = lock_unpoisoned(&LAST_FRAME);
        if !enabled() {
            return;
        }
        let now = Instant::now();
        if let Some(previous) = last.replace(now) {
            let intervals = INTERVALS_US.get_or_init(|| Mutex::new(Vec::with_capacity(4096)));
            let mut samples = lock_unpoisoned(intervals);
            if samples.len() < 4096 {
                samples.push(now.duration_since(previous).as_micros() as u64);
            }
        }
    }

    pub(super) fn start() {
        ENABLED.store(false, std::sync::atomic::Ordering::Release);
        let mut last = lock_unpoisoned(&LAST_FRAME);
        *last = None;
        let intervals = INTERVALS_US.get_or_init(|| Mutex::new(Vec::with_capacity(4096)));
        lock_unpoisoned(intervals).clear();
        ENABLED.store(true, std::sync::atomic::Ordering::Release);
    }

    pub(super) fn stop() -> Vec<u64> {
        ENABLED.store(false, std::sync::atomic::Ordering::Release);
        let _last = lock_unpoisoned(&LAST_FRAME);
        let intervals = INTERVALS_US.get_or_init(|| Mutex::new(Vec::with_capacity(4096)));
        lock_unpoisoned(intervals).clone()
    }
}

/// Observe only frames the real queue already schedules during a drag.
#[cfg(feature = "native-probe")]
pub fn observe_queue_frame(dragging: bool, window: &mut gpui_kit::Window) {
    if dragging && queue_frames::enabled() {
        window.on_next_frame(|_, _| queue_frames::record_frame());
    }
}

#[cfg(not(feature = "native-probe"))]
#[inline(always)]
pub fn observe_queue_frame(_: bool, _: &mut gpui_kit::Window) {}

#[cfg(feature = "native-probe")]
pub fn start_queue_frame_measure() {
    queue_frames::start();
}

#[cfg(feature = "native-probe")]
pub fn stop_queue_frame_measure() -> Vec<u64> {
    queue_frames::stop()
}

#[cfg(feature = "native-probe")]
mod counters {
    use std::sync::atomic::AtomicU64;

    pub(super) static COUNT: [AtomicU64; super::SURFACES.len()] =
        [const { AtomicU64::new(0) }; super::SURFACES.len()];
}

#[cfg(feature = "native-probe")]
#[inline]
pub fn record(index: usize) {
    use std::sync::atomic::Ordering;
    counters::COUNT[index].fetch_add(1, Ordering::Relaxed);
}

#[cfg(not(feature = "native-probe"))]
#[inline(always)]
pub fn record(_index: usize) {}

/// Current counts in `SURFACES` order. Available only in the measurement build.
#[cfg(feature = "native-probe")]
pub fn snapshot() -> Vec<(&'static str, u64)> {
    use std::sync::atomic::Ordering;
    SURFACES
        .iter()
        .zip(counters::COUNT.iter())
        .map(|(name, count)| (*name, count.load(Ordering::Relaxed)))
        .collect()
}

/// Zero every counter. Available only in the measurement build.
#[cfg(feature = "native-probe")]
pub fn reset() {
    use std::sync::atomic::Ordering;
    for count in counters::COUNT.iter() {
        count.store(0, Ordering::Relaxed);
    }
}

#[cfg(feature = "native-probe")]
static PLAYLIST_PICKERS_CREATED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(feature = "native-probe")]
pub fn record_playlist_picker() {
    PLAYLIST_PICKERS_CREATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(feature = "native-probe"))]
#[inline(always)]
pub fn record_playlist_picker() {}

#[cfg(feature = "native-probe")]
pub fn playlist_pickers_created() -> usize {
    PLAYLIST_PICKERS_CREATED.load(std::sync::atomic::Ordering::Relaxed)
}
