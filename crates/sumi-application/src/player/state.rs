//! Player state management
//!
//! Contains shared state, commands, and device info.

use crate::config::ResampleQuality;
use crate::processor::{AtomicVolumeParams, NoiseShaperCurve};
use arc_swap::ArcSwapOption;
use crossbeam::queue::ArrayQueue;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

mod clock;
mod diagnostics;
mod groups;
mod initialize;
mod output;
mod preload;
pub(in crate::player) mod track;
pub(crate) use preload::{GaplessCompletion, GaplessTrackPublicationAttempt};
mod queue;
mod realtime;
mod retired;
mod streaming;
#[cfg(test)]
mod test_hooks;
use self::groups::{
    DspState, GaplessPreloadState, LoadState, OutputRuntimeState, PlaybackDiagnostics,
    PlaybackEvents, RealtimePlaybackMetrics, RetiredAudioState, StreamingState,
};

fn encode_queue_entry_id(entry_id: Option<i64>) -> i64 {
    entry_id
        .filter(|value| *value >= 0)
        .unwrap_or(NO_QUEUE_ENTRY_ID)
}

fn decode_queue_entry_id(entry_id: i64) -> Option<i64> {
    (entry_id >= 0).then_some(entry_id)
}

// ============ Event Flag Constants (Task E) ============

pub const EVENT_LOAD_COMPLETE: u32 = 1 << 0;
pub const EVENT_LOAD_ERROR: u32 = 1 << 1;
pub const EVENT_TRACK_CHANGED: u32 = 1 << 2;
pub const EVENT_PLAYBACK_ENDED: u32 = 1 << 3;
pub const EVENT_NEEDS_PRELOAD: u32 = 1 << 4;
pub const EVENT_NEEDS_PRELOAD_RESET: u32 = 1 << 5;
pub const EVENT_QUEUE_UPDATED: u32 = 1 << 6;
pub const EVENT_TRACK_EOF: u32 = 1 << 7;
pub const EVENT_PLAYBACK_STARTED: u32 = 1 << 8;
pub const EVENT_PLAYBACK_PAUSED: u32 = 1 << 9;
pub const EVENT_PLAYBACK_STOPPED: u32 = 1 << 10;

pub const EVENT_PLAYBACK_SEEKED: u32 = 1 << 11;
pub const EVENT_PLAYBACK_HISTORY_UPDATED: u32 = 1 << 12;
/// Coalesced invalidation for transport snapshot fields owned by output and
/// playback-control workers. It does not represent a user-visible event.
pub(crate) const EVENT_TRANSPORT_INVALIDATED: u32 = 1 << 13;
pub(crate) const EVENT_PRELOAD_FAILED: u32 = 1 << 14;

/// The accepted format of an opened output stream, published off the realtime path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OutputInfo {
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: String,
    /// Container width of the accepted stream, independent of DSP quantization.
    pub bits_per_sample: u16,
    pub exclusive_mode: bool,
}

/// Non-realtime owner receipt outcomes published after install or cancellation.
pub const OUTCOME_IDLE: u64 = 0;
pub const OUTCOME_ACTIVATED: u64 = 2;
pub const OUTCOME_ABANDONED: u64 = 3;

pub const AUDIO_COMMAND_CODE_STOP: u64 = 1;
pub const AUDIO_COMMAND_CODE_STOP_FOR_LOAD: u64 = 2;
pub const AUDIO_COMMAND_CODE_STREAMING_LOAD_READY: u64 = 3;
const NO_QUEUE_ENTRY_ID: i64 = -1;

/// The generation-tagged claim serializes pending publication, manual intent,
/// callback claim, swap, owner install, cancellation, and app publication. Four
/// low bits encode the phase; the remaining generation never wraps in-process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u64)]
pub(crate) enum PreloadClaimPhase {
    Idle,
    Staged,
    Armed,
    Published,
    PublishedArmed,
    ClaimedNatural,
    ClaimedManual,
    Cancelled,
    SwappedNatural,
    SwappedManual,
    InstalledNatural,
    InstalledManual,
    Withdrawn,
}

const PRELOAD_CLAIM_PHASE_BITS: u32 = 4;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PendingPreloadReadiness {
    Waiting,
    Renderable,
    Unavailable,
}

const PRELOAD_CLAIM_PHASE_MASK: u64 = (1 << PRELOAD_CLAIM_PHASE_BITS) - 1;
pub(crate) const MAX_PRELOAD_CLAIM_GENERATION: u64 = u64::MAX >> PRELOAD_CLAIM_PHASE_BITS;

const fn encode_preload_claim(generation: u64, phase: PreloadClaimPhase) -> u64 {
    (generation << PRELOAD_CLAIM_PHASE_BITS) | phase as u64
}

fn decode_preload_claim(raw: u64) -> (u64, PreloadClaimPhase) {
    let phase = match raw & PRELOAD_CLAIM_PHASE_MASK {
        0 => PreloadClaimPhase::Idle,
        1 => PreloadClaimPhase::Staged,
        2 => PreloadClaimPhase::Armed,
        3 => PreloadClaimPhase::Published,
        4 => PreloadClaimPhase::PublishedArmed,
        5 => PreloadClaimPhase::ClaimedNatural,
        6 => PreloadClaimPhase::ClaimedManual,
        7 => PreloadClaimPhase::Cancelled,
        8 => PreloadClaimPhase::SwappedNatural,
        9 => PreloadClaimPhase::SwappedManual,
        10 => PreloadClaimPhase::InstalledNatural,
        11 => PreloadClaimPhase::InstalledManual,
        _ => PreloadClaimPhase::Withdrawn,
    };
    (raw >> PRELOAD_CLAIM_PHASE_BITS, phase)
}

// ============ Commands & State ============

/// Process-start monotonic epoch for the playback phase clock.
///
/// `Instant::now()` is a vDSO user-space monotonic read on Windows
/// (`QueryPerformanceCounter`), Linux (`clock_gettime(CLOCK_MONOTONIC)`), and
/// macOS (`mach_absolute_time`) — no syscall, allocation, or lock — so it is
/// safe to read from the realtime audio callback. Using a process-start epoch
/// instead of the wall clock makes every phase/staleness timestamp monotonic
/// and immune to NTP / system-time adjustments.
fn playback_clock_epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

pub(crate) fn playback_phase_time_ms() -> u64 {
    playback_clock_epoch()
        .elapsed()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

/// Load result for async loading
#[derive(Debug, Clone)]
pub struct CachedLoudness {
    pub integrated_lufs: f64,
    pub true_peak_dbtp: f64,
    pub loudness_range: Option<f64>,
}

impl CachedLoudness {
    pub fn from_track(track: &crate::loudness_db::TrackLoudness) -> Option<Self> {
        if !track.integrated_lufs.is_finite() {
            return None;
        }

        Some(Self {
            integrated_lufs: track.integrated_lufs,
            true_peak_dbtp: track.true_peak_dbtp,
            loudness_range: track.loudness_range,
        })
    }

    pub fn gain_for_target(&self, target_lufs: f64) -> Option<f64> {
        let gain = target_lufs - self.integrated_lufs;
        gain.is_finite().then_some(gain)
    }
}

#[repr(C, align(64))]
pub(crate) struct RequestedClock {
    pub(crate) seek_slot_target_frames: AtomicU64,
    /// Epoch observed by render-side invalidation and callback position guards.
    pub(crate) seek_slot_serial: AtomicU64,
    /// Request serial paired with the target and consumed independently of
    /// gapless epoch changes.
    pub(crate) seek_slot_request_generation: AtomicU64,
    /// Sequence-lock version for the control-published target and request serial.
    pub(crate) seek_slot_sequence: AtomicU64,
    /// Serializes control-side publications. The audio callback never locks it.
    seek_slot_writer: Mutex<()>,
}

#[repr(C, align(64))]
pub(crate) struct CallbackClock {
    pub(crate) position_frames: AtomicU64,
    pub(crate) seek_slot_consumed_serial: AtomicU64,
    pub(crate) seek_slot_consumed_request_generation: AtomicU64,
}

#[repr(C, align(64))]
pub(crate) struct RenderClock {
    render_clock_rate: AtomicU64,
    pub(crate) render_clock_start_frame: AtomicU64,
    pub(crate) render_clock_end_frame: AtomicU64,
    pub(crate) render_clock_anchor_ms: AtomicU64,
    render_clock_sequence: AtomicU64,
    render_clock_valid: AtomicBool,
}

pub(crate) struct PlaybackClock {
    pub(crate) requested: RequestedClock,
    pub(crate) callback: CallbackClock,
    pub(crate) render: RenderClock,
}

impl PlaybackClock {
    fn new() -> Self {
        Self {
            requested: RequestedClock {
                seek_slot_target_frames: AtomicU64::new(0),
                seek_slot_serial: AtomicU64::new(0),
                seek_slot_request_generation: AtomicU64::new(0),
                seek_slot_sequence: AtomicU64::new(0),
                seek_slot_writer: Mutex::new(()),
            },
            callback: CallbackClock {
                position_frames: AtomicU64::new(0),
                seek_slot_consumed_serial: AtomicU64::new(0),
                seek_slot_consumed_request_generation: AtomicU64::new(0),
            },
            render: RenderClock {
                render_clock_rate: AtomicU64::new(1.0f64.to_bits()),
                render_clock_start_frame: AtomicU64::new(0),
                render_clock_end_frame: AtomicU64::new(0),
                render_clock_anchor_ms: AtomicU64::new(0),
                render_clock_sequence: AtomicU64::new(0),
                render_clock_valid: AtomicBool::new(false),
            },
        }
    }

    #[inline]
    pub(crate) fn position(&self) -> u64 {
        self.callback.position_frames.load(Ordering::Relaxed)
    }

    pub(crate) fn pending_position(&self) -> Option<u64> {
        let (generation, target, _, _) = self.seek_request_snapshot()?;
        let consumed = self
            .callback
            .seek_slot_consumed_request_generation
            .load(Ordering::Acquire);
        (consumed != generation).then_some(target)
    }

    pub(crate) fn request_seek(&self, target_frame: u64) {
        self.request_seek_serial(target_frame);
    }

    pub(crate) fn advance_seek_epoch(&self) -> u64 {
        self.requested
            .seek_slot_serial
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1)
    }

    pub(crate) fn request_seek_serial(&self, target_frame: u64) -> u64 {
        let _writer = self.requested.seek_slot_writer.lock();
        let sequence = self.requested.seek_slot_sequence.load(Ordering::SeqCst);
        debug_assert_eq!(sequence & 1, 0, "seek slot writer sequence must be even");
        self.requested
            .seek_slot_sequence
            .store(sequence.wrapping_add(1), Ordering::SeqCst);
        self.requested
            .seek_slot_target_frames
            .store(target_frame, Ordering::SeqCst);
        let request_generation = self
            .requested
            .seek_slot_request_generation
            .load(Ordering::SeqCst)
            .wrapping_add(1);
        self.requested
            .seek_slot_request_generation
            .store(request_generation, Ordering::SeqCst);
        self.requested
            .seek_slot_serial
            .fetch_add(1, Ordering::SeqCst);
        self.requested
            .seek_slot_sequence
            .store(sequence.wrapping_add(2), Ordering::SeqCst);
        request_generation
    }

    #[inline]
    pub(crate) fn consume_pending_seek(&self) -> (u64, bool) {
        let Some((request_generation, target, serial, _)) = self.seek_request_snapshot() else {
            return (
                self.requested.seek_slot_serial.load(Ordering::Acquire),
                false,
            );
        };
        if request_generation
            == self
                .callback
                .seek_slot_consumed_request_generation
                .load(Ordering::Acquire)
        {
            self.callback
                .seek_slot_consumed_serial
                .store(serial, Ordering::Release);
            return (serial, false);
        }
        // This method runs on the callback thread. Control requesters publish
        // only the request slot, so the callback remains the sole normal
        // writer of `position_frames`.
        self.callback
            .position_frames
            .store(target, Ordering::Relaxed);
        self.callback
            .seek_slot_consumed_request_generation
            .store(request_generation, Ordering::Release);
        self.callback
            .seek_slot_consumed_serial
            .store(serial, Ordering::Release);
        (serial, true)
    }

    #[inline]
    pub(crate) fn publish_callback_position_after_precheck(
        &self,
        new_pos: u64,
        observed_serial: u64,
        after_precheck: impl FnOnce(),
    ) -> bool {
        if self.requested.seek_slot_serial.load(Ordering::Acquire) != observed_serial {
            self.publish_latest_seek_position();
            return false;
        }
        after_precheck();
        if self.requested.seek_slot_serial.load(Ordering::Acquire) != observed_serial {
            self.publish_latest_seek_position();
            return false;
        }
        self.callback
            .position_frames
            .store(new_pos, Ordering::Relaxed);
        if self.requested.seek_slot_serial.load(Ordering::Acquire) != observed_serial {
            self.publish_latest_seek_position();
            return false;
        }
        true
    }

    fn seek_request_snapshot(&self) -> Option<(u64, u64, u64, u64)> {
        for _ in 0..4 {
            let before = self.requested.seek_slot_sequence.load(Ordering::SeqCst);
            if before & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }

            let request_generation = self
                .requested
                .seek_slot_request_generation
                .load(Ordering::SeqCst);
            let target = self
                .requested
                .seek_slot_target_frames
                .load(Ordering::SeqCst);
            let serial = self.requested.seek_slot_serial.load(Ordering::SeqCst);
            let after = self.requested.seek_slot_sequence.load(Ordering::SeqCst);

            if before == after {
                return Some((request_generation, target, serial, after));
            }
        }

        None
    }

    fn publish_latest_seek_position(&self) {
        // A request can keep arriving while a callback repairs a stale
        // position. Bound the retries to keep the realtime path nonblocking.
        for _ in 0..4 {
            let Some((_, target, serial, sequence)) = self.seek_request_snapshot() else {
                return;
            };
            if self.requested.seek_slot_sequence.load(Ordering::SeqCst) != sequence {
                continue;
            }
            self.callback
                .position_frames
                .store(target, Ordering::Relaxed);
            if self.requested.seek_slot_serial.load(Ordering::SeqCst) == serial
                && self.requested.seek_slot_sequence.load(Ordering::SeqCst) == sequence
            {
                return;
            }
        }
    }
}

// Keep two credits available for the audio owner's active/pending RT slots.
pub(crate) const RETIRED_AUDIO_RESOURCE_CAPACITY: usize = 256;
const OWNER_RETIREMENT_ALLOWANCE: usize = 2;
const CALLBACK_RETIREMENT_CAPACITY: usize =
    RETIRED_AUDIO_RESOURCE_CAPACITY - OWNER_RETIREMENT_ALLOWANCE;

pub(crate) struct RetirementCredit {
    counter: Arc<AtomicUsize>,
    owner_slot: bool,
}

impl RetirementCredit {
    fn try_reserve(counter: &Arc<AtomicUsize>, capacity: usize, owner_slot: bool) -> Option<Self> {
        let mut current = counter.load(Ordering::Relaxed);
        loop {
            if current >= capacity {
                return None;
            }
            match counter.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Some(Self {
                        counter: Arc::clone(counter),
                        owner_slot,
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }

    fn is_owner_slot(&self) -> bool {
        self.owner_slot
    }
}

impl Drop for RetirementCredit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) struct RetiredAudioEntry {
    pub(crate) resource: RetiredAudioResource,
    // Field order is intentional: the resource is destroyed before its capacity
    // credit is returned.
    _credit: RetirementCredit,
}

impl RetiredAudioEntry {
    fn new(resource: RetiredAudioResource, credit: RetirementCredit) -> Self {
        Self {
            resource,
            _credit: credit,
        }
    }
}

/// A heap-backed resource retired by the realtime audio callback.
///
/// Heap-backed playback resources can block on the allocator when dropped, which
/// is forbidden on the audio thread. The callback hands displaced resources here
/// via [`SharedState::retire_audio_resource`] for off-thread destruction.
pub(crate) enum RetiredAudioResource {
    /// A PCM window displaced from the callback's generation-local cache.
    Window {
        _window: Arc<super::streaming::pcm_window::PcmWindow>,
    },
    /// A session realtime view displaced from the shared publication slot.
    StreamingRtView(Arc<super::streaming::rt_view::StreamingRtView>),
    /// The speculative successor reader and view are retired together.
    Crossfade {
        _view: Arc<super::streaming::rt_view::StreamingRtView>,
        _window: Arc<super::streaming::pcm_window::PcmWindow>,
    },
}

/// Commands sent to the audio thread
#[derive(Debug)]
pub enum AudioCommand {
    /// Test fixtures wait for prior control commands before staging callback state.
    #[cfg(test)]
    Fence(std::sync::mpsc::SyncSender<()>),
    Play,
    Pause,
    Stop,
    StopForLoad,
    /// Reopen the system-default output after an endpoint change.
    ReinitializeOutput,
    Shutdown,
    Seek(f64),
    SetAbLoopRegion(Box<super::ab_loop::AbLoopRegionCommand>),
    ApplyEqualizer {
        request_id: u64,
        ir_data: Option<Vec<f64>>,
        channels: usize,
        gains: [f64; 10],
        iir_enabled: bool,
        preamp_gain: f32,
    },
    SetNoiseShaperCurve {
        curve: NoiseShaperCurve,
    },
    SetTargetLufs(f64),
    RefreshLoadedLoudness,
    InstallWindowedSession {
        generation: u64,
        settings_revision: u64,
        autoplay: bool,
        start_position: f64,
        /// Loudness-DB entry resolved on the loading thread, where the database
        /// handle lives. The windowed engine has no whole-track samples, so it
        /// can neither analyze nor fall back: without this the first play of a
        /// streamed track silently ran at 0 dB.
        cached_loudness: Option<CachedLoudness>,
        session: Box<super::streaming::session::PersistentStreamingSession>,
    },
    /// Install a gapless-preloaded windowed streaming session as a pending swap
    /// target. The callback consumes it at the current track's EOF.
    InstallPendingWindowedSession {
        generation: u64,
        preload_generation: u64,
        metadata: crate::decoder::TrackMetadata,
        cached_loudness: Option<CachedLoudness>,
        session: Box<super::streaming::session::PersistentStreamingSession>,
    },
    /// Drop any pending windowed preload session without touching the active one.
    CancelPendingWindowedSession,
    LoadError {
        generation: u64,
        message: String,
    },
}

/// Repeat behavior at the end of a track or queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum RepeatMode {
    Off = 0,
    One = 1,
    All = 2,
}

impl RepeatMode {
    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => RepeatMode::One,
            2 => RepeatMode::All,
            _ => RepeatMode::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RepeatMode::Off => "off",
            RepeatMode::One => "one",
            RepeatMode::All => "all",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "off" => Some(RepeatMode::Off),
            "one" | "repeat_one" => Some(RepeatMode::One),
            "all" | "repeat_all" => Some(RepeatMode::All),
            _ => None,
        }
    }
}

/// Shuffle behavior for persistent queue ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ShuffleMode {
    Off = 0,
    On = 1,
}

impl ShuffleMode {
    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => ShuffleMode::On,
            _ => ShuffleMode::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ShuffleMode::Off => "off",
            ShuffleMode::On => "on",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "off" => Some(ShuffleMode::Off),
            "on" => Some(ShuffleMode::On),
            _ => None,
        }
    }
}

/// State of the audio player
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum PlayerState {
    Stopped = 0,
    Playing = 1,
    Paused = 2,
}

impl PlayerState {
    /// Convert from u8 (for atomic storage)
    pub fn from_u8(val: u8) -> Self {
        match val {
            1 => PlayerState::Playing,
            2 => PlayerState::Paused,
            _ => PlayerState::Stopped,
        }
    }
}

enum SourceRecovery {
    Idle,
    Opening(f64),
    Failed {
        generation: u64,
        state: PlayerState,
        position: f64,
    },
}

/// Atomic wrapper for PlayerState (P0 fix: replaces RwLock<PlayerState>)
///
/// Using AtomicU8 ensures that the audio callback can always update state
/// without risk of lock contention. This prevents EVENT_PLAYBACK_ENDED from
/// being silently dropped when try_write() would have failed.
pub struct AtomicPlayerState {
    inner: AtomicU8,
}

impl AtomicPlayerState {
    pub fn new(state: PlayerState) -> Self {
        Self {
            inner: AtomicU8::new(state as u8),
        }
    }

    #[inline]
    pub fn load(&self) -> PlayerState {
        PlayerState::from_u8(self.inner.load(Ordering::Acquire))
    }

    #[inline]
    pub fn store(&self, state: PlayerState) {
        self.inner.store(state as u8, Ordering::Release);
    }

    /// Compare-and-swap: only update if current state matches expected.
    /// Returns true if the swap was successful.
    #[inline]
    pub fn compare_exchange(&self, expected: PlayerState, new: PlayerState) -> bool {
        self.inner
            .compare_exchange(
                expected as u8,
                new as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }
}

/// Check-then-publish commit points a test can interleave with the thread that
/// invalidates them. The hook runs after the publisher's last staleness check
/// and before its first shared write.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PublishPoint {
    /// Decode worker, before it reports a failed load.
    LoadWorkerError,
    /// Audio command thread, inside the load commit, before it publishes an
    /// installed Windowed session.
    StreamingInstall,
}

#[cfg(test)]
type BeforePublishHook = (PublishPoint, Box<dyn FnOnce() + Send>);

/// Shared state between audio thread and main thread
pub struct SharedState {
    pub(in crate::player) identity: RwLock<track::TrackIdentity>,
    pub(crate) stretch: super::stretch::playback::State,
    pub state: AtomicPlayerState,
    pub(crate) playback_clock: PlaybackClock,
    /// Control threads publish seeks through a serialized sequence-protected
    /// request slot. They never write `position_frames`. The callback consumes
    /// the newest stable target and owns normal position publication, so a
    /// render derived from an older position cannot erase a newly published
    /// seek. `seek_slot_request_generation` pairs each control target with its
    /// request serial. `seek_slot_serial` is an epoch for callback-side
    /// invalidation and advances for control seeks and gapless boundaries.
    pub sample_rate: AtomicU64,
    pub channels: AtomicU64,
    pub total_frames: AtomicU64,
    pub(crate) streaming: StreamingState,
    pub(crate) preload: GaplessPreloadState,
    pub(crate) diagnostics: PlaybackDiagnostics,
    pub(crate) realtime_metrics: RealtimePlaybackMetrics,
    pub exclusive_mode: AtomicBool,
    pub(crate) settings_runtime: super::settings_runtime::RuntimeSettingsState,
    pub(crate) fade: super::fade::FadeControl,
    pub(crate) crossfade_enabled: AtomicBool,
    pub(crate) crossfade_duration_ms: AtomicU64,
    pub prefer_default_output_config: AtomicBool,
    pub device_id: std::sync::atomic::AtomicI64,
    pub(super) volume_params: Arc<AtomicVolumeParams>,
    /// Serializes persistent cache writes with clear and limit operations. The
    /// epoch value invalidates lyric writers after a clear; motion-cover writers
    /// use the same guard to reject pre-clear work and keep trimming ordered.
    pub(crate) cache_writes: Arc<parking_lot::RwLock<u64>>,
    pub(crate) dsp: DspState,

    // Async loading state
    pub(crate) loading: LoadState,
    /// Control-side snapshot only; never read or written by an audio callback.
    pub(crate) output: RwLock<Option<OutputInfo>>,
    pub(crate) output_runtime: OutputRuntimeState,

    // Audio/worker writers use fetch_or(EVENT_*, Release). The application event
    // bridge alone consumes the bitmask with swap(0, AcqRel); adapters subscribe
    // to the resulting domain events.
    pub(crate) events: PlaybackEvents,
    current_queue_entry_id: AtomicI64,
    pub repeat_mode: AtomicU8,
    pub shuffle_mode: AtomicU8,

    // Track metadata
    pub pending_metadata: RwLock<Option<crate::decoder::TrackMetadata>>,
    pub pending_cached_loudness: RwLock<Option<CachedLoudness>>,

    // The audio callback retires displaced windows and streaming views here for
    // destruction by the audio control loop. See `RetiredAudioResource`.
    pub(crate) retired: RetiredAudioState,
    /// One-shot interleaving hooks. Never reached from a callback.
    #[cfg(test)]
    before_publish_hooks: parking_lot::Mutex<Vec<BeforePublishHook>>,
}

impl SharedState {
    /// Protect source publication while background maintenance acts on an unused path.
    /// The action runs outside the audio callback, under the load → preload lock order.
    pub(crate) fn with_unused_source<T>(
        &self,
        path: &std::path::Path,
        action: impl FnOnce() -> T,
    ) -> Option<T> {
        let _load = self.loading.load_publication.lock();
        let _preload = self.preload.preload_publication.lock();
        let identity = self.track_identity();
        let pending = self.preload.pending_file_path.read();
        let in_use = [identity.file_path.as_deref(), pending.as_deref()]
            .into_iter()
            .flatten()
            .any(|source| std::path::Path::new(source) == path);
        drop(pending);
        drop(identity);
        if in_use { None } else { Some(action()) }
    }

    /// Control-side readback from the same publisher used by the DSP.
    pub(crate) fn volume(&self) -> f64 {
        self.volume_params.read().volume
    }

    pub(in crate::player) fn begin_source_open(&self, position: f64) {
        *self.loading.source_recovery.lock() = SourceRecovery::Opening(position);
    }

    pub(in crate::player) fn clear_source_recovery(&self) {
        *self.loading.source_recovery.lock() = SourceRecovery::Idle;
    }

    /// Called by the audio owner under load_publication, never by the callback.
    pub(crate) fn record_source_failure(&self, generation: u64) -> PlayerState {
        let mut recovery = self.loading.source_recovery.lock();
        let state = PlayerState::from_u8(
            self.state
                .inner
                .swap(PlayerState::Stopped as u8, Ordering::AcqRel),
        );
        let position = match *recovery {
            SourceRecovery::Opening(start) => start,
            SourceRecovery::Failed { .. } => return state,
            SourceRecovery::Idle => {
                let frame = self
                    .playback_clock
                    .pending_position()
                    .unwrap_or_else(|| self.position_frames());
                frame as f64 / self.sample_rate.load(Ordering::Acquire).max(1) as f64
            }
        };
        *recovery = SourceRecovery::Failed {
            generation,
            state,
            position,
        };
        state
    }

    pub(crate) fn failed_source(&self) -> Option<(PlayerState, f64)> {
        match *self.loading.source_recovery.lock() {
            SourceRecovery::Failed {
                generation,
                state,
                position,
            } if generation == self.loading.load_generation.load(Ordering::Acquire) => {
                Some((state, position))
            }
            _ => None,
        }
    }

    /// Returns true when a track is loaded on the player but its streaming
    /// session has failed or been retired, so a bare `Play` cannot resume
    /// without reloading the source.
    pub(crate) fn current_session_requires_reload(&self) -> bool {
        if self.loading.is_loading.load(Ordering::Acquire) {
            return false;
        }
        if self.loading.load_error.read().is_some() {
            return true;
        }
        match self.streaming.windowed_session_rt.load().as_ref() {
            Some(rt) => matches!(
                rt.producer().decode_state,
                super::streaming::rt_view::StreamingDecodeState::Failed
                    | super::streaming::rt_view::StreamingDecodeState::Inactive
            ),
            None => self.track_identity().file_path.is_some(),
        }
    }
}

fn resample_quality_to_u8(quality: ResampleQuality) -> u8 {
    match quality {
        ResampleQuality::Low => 0,
        ResampleQuality::Standard => 1,
        ResampleQuality::High => 2,
        ResampleQuality::UltraHigh => 3,
    }
}

fn resample_quality_from_u8(value: u8) -> ResampleQuality {
    match value {
        0 => ResampleQuality::Low,
        1 => ResampleQuality::Standard,
        3 => ResampleQuality::UltraHigh,
        _ => ResampleQuality::High,
    }
}

#[cfg(test)]
mod tests;

/// Audio device info
#[derive(Debug, Clone, Serialize)]
pub struct AudioDeviceInfo {
    pub id: usize,
    pub name: String,
    /// Stable output identity for settings such as per-device volume memory.
    /// Missing when the platform cannot identify this device unambiguously.
    #[serde(skip_serializing)]
    pub stable_id: Option<String>,
    pub is_default: bool,
    pub sample_rate: Option<u32>,
}
