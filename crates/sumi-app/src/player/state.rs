//! Player state management
//!
//! Contains shared state, commands, and device info.

use crate::config::ResampleQuality;
use crate::processor::{DspChain, NoiseShaperCurve};
use arc_swap::{ArcSwap, ArcSwapOption};
use crossbeam::queue::ArrayQueue;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use super::streaming::memory::DecodedMemoryLease;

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
pub(crate) const EVENT_OUTPUT_CHANGED: u32 = 1 << 13;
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

/// `streaming_promote_outcome` values. `IDLE` means no promote has ever been
/// requested; a request writes `PENDING` and the callback replaces it.
pub const OUTCOME_IDLE: u64 = 0;
pub const OUTCOME_PENDING: u64 = 1;
pub const OUTCOME_ACTIVATED: u64 = 2;
pub const OUTCOME_ABANDONED: u64 = 3;

pub const AUDIO_COMMAND_CODE_STOP: u64 = 1;
pub const AUDIO_COMMAND_CODE_STOP_FOR_LOAD: u64 = 2;
pub const AUDIO_COMMAND_CODE_STREAMING_LOAD_READY: u64 = 3;
pub const AUDIO_COMMAND_CODE_ENSURE_PLAYBACK_PROGRESS: u64 = 4;
pub(crate) const PLAYBACK_PROGRESS_AFTER_PLAY_GRACE_MS: u64 = 300;
pub(crate) const PLAYBACK_PROGRESS_REPLAY_GRACE_MS: u64 = 150;
const NO_QUEUE_ENTRY_ID: i64 = -1;
/// `SharedState::preload_claim`: the callback may swap the staged preload in.
const PRELOAD_STAGED: u8 = 0;
/// The callback swapped it in; its identity awaits publication.
const PRELOAD_SWAPPED: u8 = 1;
/// The control side cancelled, promoted or published it.
const PRELOAD_WITHDRAWN: u8 = 2;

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

#[derive(Debug, Clone)]
pub struct LoadResult {
    pub samples: Vec<f64>,
    pub(crate) reservation: Option<Arc<DecodedMemoryLease>>,
    pub sample_rate: u32,
    pub channels: usize,
    pub total_frames: u64,
    pub file_path: String,
    pub cached_loudness: Option<CachedLoudness>,
    /// Track metadata (title, artist, album, cover art)
    pub metadata: crate::decoder::TrackMetadata,
}

#[repr(C, align(64))]
pub(crate) struct RequestedClock {
    pub(crate) seek_slot_target_frames: AtomicU64,
    pub(crate) seek_slot_serial: AtomicU64,
}

#[repr(C, align(64))]
pub(crate) struct CallbackClock {
    pub(crate) position_frames: AtomicU64,
    pub(crate) seek_slot_consumed_serial: AtomicU64,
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
            },
            callback: CallbackClock {
                position_frames: AtomicU64::new(0),
                seek_slot_consumed_serial: AtomicU64::new(0),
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

    pub(crate) fn request_seek(&self, target_frame: u64) {
        self.request_seek_serial(target_frame);
    }

    pub(crate) fn request_seek_serial(&self, target_frame: u64) -> u64 {
        self.requested
            .seek_slot_target_frames
            .store(target_frame, Ordering::Release);
        let serial = self
            .requested
            .seek_slot_serial
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        self.callback
            .position_frames
            .store(target_frame, Ordering::Relaxed);
        serial
    }

    #[inline]
    pub(crate) fn consume_pending_seek(&self) -> (u64, bool) {
        let serial = self.requested.seek_slot_serial.load(Ordering::Acquire);
        if serial
            == self
                .callback
                .seek_slot_consumed_serial
                .load(Ordering::Acquire)
        {
            return (serial, false);
        }
        let target = self
            .requested
            .seek_slot_target_frames
            .load(Ordering::Acquire);
        self.callback
            .seek_slot_consumed_serial
            .store(serial, Ordering::Release);
        self.callback
            .position_frames
            .store(target, Ordering::Relaxed);
        (serial, true)
    }

    #[inline]
    pub(crate) fn publish_callback_position_after_precheck(
        &self,
        new_pos: u64,
        observed_serial: u64,
        after_precheck: impl FnOnce(),
    ) -> bool {
        if self.requested.seek_slot_serial.load(Ordering::Relaxed) != observed_serial {
            return false;
        }
        after_precheck();
        self.callback
            .position_frames
            .store(new_pos, Ordering::Relaxed);
        if self.requested.seek_slot_serial.load(Ordering::Acquire) != observed_serial {
            let target = self
                .requested
                .seek_slot_target_frames
                .load(Ordering::Acquire);
            self.callback
                .position_frames
                .store(target, Ordering::Relaxed);
            return false;
        }
        true
    }
}

/// A heap-backed resource retired by the realtime audio callback.
///
/// Dropping a large `Vec<f64>` or a `DspChain` frees heap memory, which can block
/// on the allocator — forbidden on the audio thread (see backend quality
/// guidelines). The callback hands these here via
/// [`SharedState::retire_audio_resource`] and the audio command loop drops them
/// off the realtime thread.
pub(crate) enum RetiredAudioResource {
    /// A decoded playback buffer swapped out (e.g. at a gapless track change).
    Buffer {
        samples: Arc<Vec<f64>>,
        reservation: Option<Arc<DecodedMemoryLease>>,
    },
    /// A DSP chain replaced on a format change.
    Chain(DspChain),
    /// A PCM window displaced from the callback's generation-local cache.
    Window(Arc<super::streaming::pcm_window::PcmWindow>),
    /// A session realtime view displaced from the shared publication slot.
    StreamingRtView(Arc<super::streaming::rt_view::StreamingRtView>),
}

/// Commands sent to the audio thread
#[derive(Debug)]
pub enum AudioCommand {
    Play,
    Pause,
    Stop,
    StopForLoad,
    Shutdown,
    Seek(f64),
    SetAbLoopRegion(Box<super::ab_loop::AbLoopRegionCommand>),
    EnsurePlaybackProgress {
        generation: u64,
        replay_attempted: bool,
    },
    SetExternalIrConvolver {
        ir_data: Vec<f64>,
        channels: usize,
    },
    ClearExternalIrConvolver,
    SetFirConvolver {
        ir_data: Vec<f64>,
        channels: usize,
    },
    ClearFirConvolver,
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
    LoadComplete {
        generation: u64,
        settings_revision: u64,
        result: LoadResult,
    },
    InstallStreamingV2Session {
        generation: u64,
        settings_revision: u64,
        autoplay: bool,
        /// Loudness-DB entry resolved on the loading thread, where the database
        /// handle lives. The windowed engine has no whole-track samples, so it
        /// can neither analyze nor fall back: without this the first play of a
        /// streamed track silently ran at 0 dB.
        cached_loudness: Option<CachedLoudness>,
        session: Box<super::streaming::session::PersistentStreamingSession>,
    },
    /// Install a gapless-preloaded v2 streaming session as a pending swap
    /// target. The callback consumes it at the current track's EOF.
    InstallPendingStreamingV2Session {
        generation: u64,
        preload_generation: u64,
        metadata: crate::decoder::TrackMetadata,
        session: Box<super::streaming::session::PersistentStreamingSession>,
    },
    /// Drop any pending v2 preload session without touching the active one.
    CancelPendingStreamingV2Session,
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

type RetiredAudioBuffer = (Arc<Vec<f64>>, Option<Arc<DecodedMemoryLease>>);

/// Check-then-publish commit points a test can interleave with the thread that
/// invalidates them. The hook runs after the publisher's last staleness check
/// and before its first shared write.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PublishPoint {
    /// Decode worker, before it reports a failed load.
    LoadWorkerError,
    /// Audio command thread, inside the load commit, before it publishes an
    /// installed V2 session.
    StreamingInstall,
}

#[cfg(test)]
type BeforePublishHook = (PublishPoint, Box<dyn FnOnce() + Send>);

/// Shared state between audio thread and main thread
pub struct SharedState {
    pub(crate) stretch: super::stretch::playback::State,
    pub state: AtomicPlayerState,
    pub(crate) playback_clock: PlaybackClock,
    /// Lock-free seek-request slot (M1 fix). Non-callback writers must not
    /// bare-store `position_frames` for authoritative position changes (seek,
    /// stop, track load): a store landing between the audio callback's
    /// top-of-invocation position load and one of its incremental publishes
    /// would be silently clobbered. Instead they publish through
    /// [`SharedState::request_seek_to_frame`]: target first (`Release`), then a
    /// `seek_slot_serial` bump (`AcqRel`). The callback consumes the slot at
    /// the top of every invocation and re-checks the serial before each of its
    /// own `position_frames` publishes, so a requester's store can never be
    /// overwritten by stale callback-derived positions.
    /// Monotonic serial bumped after each `seek_slot_target_frames` store.
    /// Two near-simultaneous requesters resolve to whichever target was stored
    /// last (both were user intents milliseconds apart); the callback applying
    /// serial N always reads a target at least as new as the older request.
    /// Last serial the audio callback consumed. Written only by the callback
    /// (single active consumer); shared so a rebuilt output stream does not
    /// re-apply an old, already-consumed seek target.
    pub sample_rate: AtomicU64,
    pub channels: AtomicU64,
    pub total_frames: AtomicU64,
    pub spectrum_data: ArcSwap<super::spectrum::SpectrumFrame>,
    pub spectrum_wanted: AtomicBool,
    pub spectrum_requested_at: AtomicU64,
    /// Audio sample buffer — lock-free via ArcSwap for realtime-safe reads
    /// from the audio callback. Writers (load, gapless swap) call .store()
    /// which is an atomic pointer swap; readers call .load() which never blocks.
    pub audio_buffer: ArcSwap<Vec<f64>>,
    pub(crate) audio_buffer_reservation: ArcSwapOption<DecodedMemoryLease>,
    pub(crate) streaming_v2_rt: ArcSwapOption<super::streaming::rt_view::StreamingRtView>,
    pub(crate) streaming_v2_enabled: AtomicBool,
    /// Realtime publication slot for a gapless-preloaded v2 streaming session.
    /// The callback consumes it atomically at the track boundary; the audio
    /// thread owns the backing `PersistentStreamingSession` until then.
    pub(crate) streaming_pending_v2_rt: ArcSwapOption<super::streaming::rt_view::StreamingRtView>,
    /// Mirrors `pending_ready` for the v2 preload slot.
    pub(crate) streaming_pending_ready: AtomicBool,
    /// Set by the callback after it swapped the pending v2 RT into the active
    /// slot; the audio thread consumes it to swap `streaming_session` and
    /// retire the displaced session on the non-RT side.
    pub(crate) streaming_swap_requested: AtomicBool,
    /// Set by the audio thread when a manual next wants a ready v2 preload
    /// promoted *before* the current track reaches EOF. The callback consumes
    /// it through the same `try_activate_pending_v2` path it already uses at a
    /// natural boundary, so there is exactly one swap protocol.
    pub(crate) streaming_promote_requested: AtomicBool,
    /// `OUTCOME_PENDING` while a manual promote is outstanding, otherwise the
    /// result the callback published. The requesting control thread waits on
    /// this instead of guessing from track identity.
    pub(crate) streaming_promote_outcome: AtomicU64,
    /// Generation the outstanding promote was admitted under, so a request that
    /// outlives its load is discarded instead of swapping a stale session.
    pub(crate) streaming_promote_generation: AtomicU64,
    /// Cumulative manual-next outcomes. A promote that "worked" is only
    /// believable if the activated counter moved; the abandoned counter names
    /// the honest fallback instead of leaving a fast number unexplained.
    pub manual_next_promote_requested_count: AtomicU64,
    pub manual_next_promote_activated_count: AtomicU64,
    pub manual_next_promote_abandoned_count: AtomicU64,
    /// Callback-side visibility of an armed request. `seen > requested` means a
    /// request stayed armed across callbacks; `seen == 0` means the callback
    /// never reached the promote branch at all, which is a different bug from a
    /// swap that declined.
    pub manual_next_promote_seen_count: AtomicU64,
    pub manual_next_promote_waiting_count: AtomicU64,
    /// How many manual-next waits returned because the preload was genuinely
    /// ready, versus returning immediately because it could not be.
    pub manual_next_ready_count: AtomicU64,
    pub manual_next_unavailable_count: AtomicU64,
    /// Cumulative decode-path fallbacks. These are the only honest evidence for
    /// whether the legacy whole-track decode is still reachable in this build:
    /// a fallback because the window engine cannot open the source names a real
    /// input, while a fallback from the settings rollback only names a switch.
    pub legacy_decode_disabled_count: AtomicU64,
    pub legacy_decode_scheme_fallback_count: AtomicU64,
    /// `total_frames` of the pending v2 session (published with the RT).
    /// `total_frames` of the pending v2 session (published with the RT).
    pub(crate) streaming_pending_total_frames: AtomicU64,
    /// Load generation the pending v2 session was installed for. The callback
    /// compares it against `load_generation` before swapping.
    pub(crate) streaming_pending_generation: AtomicU64,
    /// Set by the callback when v2 playback ends without a consumable pending
    /// slot (end-of-queue); the audio thread then retires the staged preload
    /// session so the ledger does not keep charging a dead 128 MiB window.
    pub(crate) streaming_pending_abandon_generation: AtomicU64,
    /// Channel count of the pending v2 session (source-resolved). The callback
    /// must publish it alongside the RT swap because the window engine renders
    /// at the source channel count (no channel resampling).
    pub(crate) streaming_pending_channels: AtomicU64,
    pub streaming_active: AtomicBool,
    pub streaming_decode_finished: AtomicBool,
    pub streaming_first_chunk_ms: AtomicU64,
    pub streaming_ready_sent_ms: AtomicU64,
    pub streaming_ready_ms: AtomicU64,
    pub streaming_finished_ms: AtomicU64,
    pub exclusive_mode: AtomicBool,
    pub(crate) settings_runtime: super::settings_runtime::RuntimeSettingsState,
    pub prefer_default_output_config: AtomicBool,
    pub device_id: std::sync::atomic::AtomicI64,
    pub volume: std::sync::atomic::AtomicU64,
    pub file_path: RwLock<Option<String>>,
    pub(crate) cache_writes: parking_lot::RwLock<()>,
    pub eq_type: RwLock<String>,
    pub noise_shaper_curve: RwLock<NoiseShaperCurve>,

    // Gapless playback fields
    /// Pending audio buffer for gapless transition — lock-free via ArcSwap.
    /// The preload thread stores the decoded next-track samples here;
    /// the audio callback atomically swaps it into audio_buffer at track boundary.
    pub pending_buffer: ArcSwapOption<Vec<f64>>,
    pub(crate) pending_buffer_reservation: ArcSwapOption<DecodedMemoryLease>,
    pub pending_total_frames: AtomicU64,
    pub pending_sample_rate: AtomicU64,
    pub pending_channels: AtomicU64,
    pub pending_file_path: RwLock<Option<String>>,
    pending_queue_entry_id: AtomicI64,
    pub needs_preload: AtomicBool,
    pub(crate) queue_preload_disabled: AtomicBool,
    pub pending_ready: AtomicBool,
    pub dsp_reset_pending: AtomicBool,
    /// Signal to cancel ongoing preload thread (Defect 31 fix)
    pub cancel_preload_signal: AtomicBool,
    /// Pending target gain for next track (set during gapless preload, applied after buffer swap)
    /// Fixes Defect 22: Prevents premature gain update during gapless preload
    pub pending_target_gain_db: std::sync::atomic::AtomicU64, // Stored as bits of f64

    // Gapless: deferred metadata for main-thread pickup after track switch.
    // Audio callback sets gapless_swap_pending=true; main thread (WS pusher) reads these
    // and copies into file_path / track_metadata / current_track_path, then clears.
    pub gapless_swap_pending: AtomicBool,

    // Async loading state
    pub is_loading: AtomicBool,
    pub load_progress: AtomicU64, // Percentage (0-100)
    pub load_error: RwLock<Option<String>>,
    pub load_error_count: AtomicU64,
    pub last_decode_duration_ms: AtomicU64,
    pub last_decode_input_frames: AtomicU64,
    pub last_decode_output_samples: AtomicU64,
    pub last_decode_chunk_count: AtomicU64,
    pub last_decode_throughput_frames_per_sec: AtomicU64,
    pub load_request_started_ms: AtomicU64,
    pub load_request_returned_ms: AtomicU64,
    pub decode_started_ms: AtomicU64,
    pub decode_finished_ms: AtomicU64,
    pub loudness_started_ms: AtomicU64,
    pub loudness_finished_ms: AtomicU64,
    pub background_loudness_started_ms: AtomicU64,
    pub background_loudness_finished_ms: AtomicU64,
    pub background_loudness_applied_ms: AtomicU64,
    pub load_complete_applied_ms: AtomicU64,
    pub output_prepare_started_ms: AtomicU64,
    pub output_prepare_finished_ms: AtomicU64,
    pub stream_build_started_ms: AtomicU64,
    pub stream_build_finished_ms: AtomicU64,
    pub stream_play_returned_ms: AtomicU64,
    pub stream_play_generation: AtomicU64,
    pub seek_phase_generation: AtomicU64,
    /// Accepted control seeks, retained across loads for snapshot recovery.
    pub seek_revision: AtomicU64,
    pub seek_request_started_ms: AtomicU64,
    pub seek_request_returned_ms: AtomicU64,
    pub seek_generation_applied_ms: AtomicU64,
    pub seek_decoder_open_started_ms: AtomicU64,
    pub seek_decoder_open_finished_ms: AtomicU64,
    pub seek_decoder_seek_started_ms: AtomicU64,
    pub seek_decoder_seek_finished_ms: AtomicU64,
    pub seek_first_chunk_ms: AtomicU64,
    pub seek_ready_sent_ms: AtomicU64,
    pub seek_ready_ms: AtomicU64,
    pub seek_first_position_advanced_ms: AtomicU64,
    pub streaming_ready_play_requested_ms: AtomicU64,
    pub streaming_ready_play_completed_ms: AtomicU64,
    pub streaming_ready_play_start_playback_ms: AtomicU64,
    pub streaming_ready_play_skipped_ms: AtomicU64,
    pub audio_command_stop_received_ms: AtomicU64,
    pub audio_command_stop_completed_ms: AtomicU64,
    pub audio_command_stop_for_load_received_ms: AtomicU64,
    pub audio_command_stop_for_load_completed_ms: AtomicU64,
    pub audio_command_streaming_ready_received_ms: AtomicU64,
    pub audio_command_streaming_ready_completed_ms: AtomicU64,
    pub audio_command_ensure_progress_received_ms: AtomicU64,
    pub audio_command_ensure_progress_completed_ms: AtomicU64,
    pub playback_recovery_requested_ms: AtomicU64,
    pub playback_recovery_count: AtomicU64,
    pub audio_command_received_count: AtomicU64,
    pub audio_command_completed_count: AtomicU64,
    pub audio_command_last_received_code: AtomicU64,
    pub audio_command_last_completed_code: AtomicU64,
    /// Control-side snapshot only; never read or written by an audio callback.
    pub(crate) output: RwLock<Option<OutputInfo>>,
    pub active_stream_source_sample_rate: AtomicU64,
    pub active_stream_output_sample_rate: AtomicU64,
    pub active_stream_source_channels: AtomicU64,
    pub active_stream_channels: AtomicU64,
    pub active_stream_device_id: std::sync::atomic::AtomicI64,
    pub active_stream_exclusive_mode: AtomicBool,
    active_stream_requested_device_id: std::sync::atomic::AtomicI64,
    active_stream_requested_exclusive_mode: AtomicBool,
    pub active_stream_prefer_default_output_config: AtomicBool,
    pub active_stream_running: AtomicBool,
    pub parked_output_stream_count: AtomicU64,
    pub parked_output_stream_release_count: AtomicU64,
    /// Cumulative device-format negotiation cache lookups. A hit means the
    /// 660-827 ms `supported_output_configs()` enumeration was skipped for this
    /// load; surfaced through diagnostics so the improvement is provable from a
    /// real run instead of inferred from wall time.
    pub output_negotiation_cache_hit_count: AtomicU64,
    pub output_negotiation_cache_miss_count: AtomicU64,
    pub output_callback_activity_count: AtomicU64,
    pub output_callback_after_play_ms: AtomicU64,
    pub output_callback_silenced_inactive_count: AtomicU64,
    pub output_callback_silenced_loading_count: AtomicU64,
    pub output_callback_silenced_stream_mismatch_count: AtomicU64,
    pub first_callback_after_play_ms: AtomicU64,
    pub first_position_advanced_ms: AtomicU64,
    pub playback_progress_generation: AtomicU64,
    pub decode_budget_rejection_count: AtomicU64,
    pub audio_underrun_count: AtomicU64,
    /// Count of DSP stage failures observed on the audio thread. The callback
    /// must never panic, so a rejected rate/reset/process is counted here and
    /// surfaced through the diagnostics plane instead.
    pub dsp_stage_error_count: AtomicU64,
    pub audio_underrun_silence_frames: AtomicU64,
    pub audio_buffer_output_shortfall_count: AtomicU64,
    pub audio_buffer_output_shortfall_frames: AtomicU64,
    pub streaming_output_shortfall_count: AtomicU64,
    pub streaming_output_shortfall_frames: AtomicU64,
    pub ws_spectrum_event_count: AtomicU64,
    pub ws_position_event_count: AtomicU64,

    // WebSocket event flags — unified bitmask (Task E)
    // Writers: audio thread or async tasks use fetch_or(EVENT_*, Release)
    // Reader: WebSocket pusher uses swap(0, AcqRel) to atomically take all events
    pub event_flags: std::sync::atomic::AtomicU32,
    /// Monotonic EOF signal for backend supervisors. This is separate from
    /// event_flags because WebSocket handlers consume event_flags with swap().
    pub playback_end_count: AtomicU64,
    pub current_track_path: RwLock<Option<String>>, // Current track for notifications
    current_queue_entry_id: AtomicI64,
    pub repeat_mode: AtomicU8,
    pub shuffle_mode: AtomicU8,

    // Track metadata
    pub track_metadata: RwLock<crate::decoder::TrackMetadata>,
    pub pending_metadata: RwLock<Option<crate::decoder::TrackMetadata>>,
    pub current_cached_loudness: RwLock<Option<CachedLoudness>>,
    pub pending_cached_loudness: RwLock<Option<CachedLoudness>>,
    /// Monotonic generation for explicit track loads. Async decode results must
    /// match this value before they are allowed to replace current playback.
    pub load_generation: AtomicU64,
    /// Monotonic generation for gapless preload jobs. Cancelling or starting a
    /// new preload invalidates older preload worker threads.
    pub preload_generation: AtomicU64,
    pub preload_inflight_generation: AtomicU64,
    preload_failed_load_generation: AtomicU64,
    preload_failed_preload_generation: AtomicU64,
    preload_failed_entry_id: AtomicI64,
    preload_failure_entry: Mutex<Option<(i64, u64)>>,
    /// Who owns the staged preload: see [`SharedState::claim_staged_preload`].
    preload_claim: AtomicU8,
    /// Off-RT publication/cancellation barrier. Never acquired by a callback.
    pub(crate) preload_publication: parking_lot::Mutex<()>,
    /// Off-RT commit boundary for track loads: `load_generation` changes and
    /// every publication guarded by it happen under this lock. Never acquired
    /// by a callback. Taken before `preload_publication` when both are held.
    pub(crate) load_publication: parking_lot::Mutex<()>,

    // Output format info (Defect 37 fix: for NoiseShaper bit depth)
    pub output_bits: std::sync::atomic::AtomicU32,
    /// Resampler quality consumed when a new output stream is built. This is
    /// an actuator cache, not a persistence source of truth.
    resample_quality: AtomicU8,

    // H-channel fix: signal callback to swap in a prebuilt DspChain when format changes
    pub dsp_needs_rebuild: AtomicBool,
    pub pending_dsp_chain: ArrayQueue<DspChain>,

    // Realtime drop offload: the audio callback pushes heap-backed resources here
    // (swapped-out buffers and replaced DSP chains) instead
    // of dropping them inline; the audio command loop drains and drops them off the
    // realtime thread. See `RetiredAudioResource`.
    pub(crate) retired_resources: ArrayQueue<RetiredAudioResource>,
    /// Diagnostics: times the graveyard was full and a resource had to be dropped
    /// on the realtime thread as a last resort.
    pub retired_resource_drop_in_rt_count: AtomicU64,
    /// One-shot interleaving hooks. Never reached from a callback.
    #[cfg(test)]
    before_publish_hooks: parking_lot::Mutex<Vec<BeforePublishHook>>,
}

impl SharedState {
    pub(crate) fn current_queue_entry_id(&self) -> Option<i64> {
        decode_queue_entry_id(self.current_queue_entry_id.load(Ordering::Acquire))
    }

    pub(crate) fn set_current_queue_entry_id(&self, entry_id: Option<i64>) {
        self.current_queue_entry_id
            .store(encode_queue_entry_id(entry_id), Ordering::Release);
    }

    pub(crate) fn pending_queue_entry_id(&self) -> Option<i64> {
        decode_queue_entry_id(self.pending_queue_entry_id.load(Ordering::Acquire))
    }

    pub(crate) fn set_pending_queue_entry_id(&self, entry_id: Option<i64>) {
        self.pending_queue_entry_id
            .store(encode_queue_entry_id(entry_id), Ordering::Release);
    }

    /// Publish the pending path and queue identity under one lock order.
    /// Cleanup paths use the same order so an older preload cannot clear a
    /// newer request between publishing the id and path.
    pub(crate) fn publish_pending_preload(&self, path: String, entry_id: Option<i64>) {
        let mut pending_path = self.pending_file_path.write();
        self.set_pending_queue_entry_id(entry_id);
        *pending_path = Some(path);
    }

    pub(crate) fn begin_preload(&self, path: String, entry_id: Option<i64>) -> Result<u64, String> {
        let _publication = self.preload_publication.lock();
        if self.pending_ready.load(Ordering::Acquire)
            || self.streaming_pending_ready.load(Ordering::Acquire)
            || self.gapless_swap_pending.load(Ordering::Acquire)
        {
            return Err("Gapless preload is ready or awaiting metadata publication".into());
        }
        let generation = self.preload_generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.clear_preload_failure();
        self.preload_claim.store(PRELOAD_STAGED, Ordering::Release);
        self.needs_preload.store(false, Ordering::Release);
        self.cancel_preload_signal.store(false, Ordering::Release);
        *self.pending_metadata.write() = None;
        *self.pending_cached_loudness.write() = None;
        self.publish_pending_preload(path, entry_id);
        self.preload_inflight_generation
            .store(generation, Ordering::Release);
        Ok(generation)
    }

    /// Commit a load's publication: `None` once a newer load or a cancel
    /// superseded `generation`. The guard keeps both out until it drops.
    pub(crate) fn lock_load_publication(
        &self,
        generation: u64,
    ) -> Option<parking_lot::MutexGuard<'_, ()>> {
        let publication = self.load_publication.lock();
        (self.load_generation.load(Ordering::Acquire) == generation).then_some(publication)
    }

    pub(crate) fn lock_preload_publication(
        &self,
        generation: u64,
    ) -> Option<parking_lot::MutexGuard<'_, ()>> {
        let publication = self.preload_publication.lock();
        if self.preload_generation.load(Ordering::Acquire) != generation
            || self.cancel_preload_signal.load(Ordering::Acquire)
        {
            None
        } else {
            Some(publication)
        }
    }

    /// The callback takes the staged preload for a swap. One compare-exchange
    /// decides between it and a control-side cancel or manual promote, neither
    /// of which the callback can exclude with a lock. After it succeeds the
    /// pending path, queue entry and metadata belong to the promoted track
    /// until the post-swap publication consumes them.
    pub(crate) fn preload_swap_claimed(&self) -> bool {
        self.preload_claim.load(Ordering::Acquire) == PRELOAD_SWAPPED
    }

    pub(crate) fn claim_staged_preload(&self) -> bool {
        self.preload_claim
            .compare_exchange(
                PRELOAD_STAGED,
                PRELOAD_SWAPPED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// The callback could not complete a swap it claimed.
    pub(crate) fn unclaim_staged_preload(&self) {
        let _ = self.preload_claim.compare_exchange(
            PRELOAD_SWAPPED,
            PRELOAD_STAGED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Control side, under `preload_publication`: take the staged preload away
    /// from the callback. `false` when the callback already swapped it in.
    pub(crate) fn withdraw_staged_preload(&self) -> bool {
        self.preload_claim
            .compare_exchange(
                PRELOAD_STAGED,
                PRELOAD_WITHDRAWN,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_or_else(|claim| claim != PRELOAD_SWAPPED, |_| true)
    }

    /// The swap's pending identity was published or discarded; under
    /// `preload_publication`. Returns whether a swap was awaiting publication;
    /// without one the claim is left alone, because every completed load also
    /// raises a track change and a preload may already be staged behind it.
    pub(crate) fn finish_gapless_swap(&self) -> bool {
        let swapped = self.gapless_swap_pending.swap(false, Ordering::AcqRel);
        if swapped {
            self.preload_claim
                .store(PRELOAD_WITHDRAWN, Ordering::Release);
        }
        swapped
    }

    pub(crate) fn clear_pending_preload_if_matches(
        &self,
        path: &str,
        entry_id: Option<i64>,
    ) -> bool {
        let mut pending_path = self.pending_file_path.write();
        if pending_path.as_deref() != Some(path) || self.pending_queue_entry_id() != entry_id {
            return false;
        }
        self.set_pending_queue_entry_id(None);
        *pending_path = None;
        self.preload_inflight_generation.store(0, Ordering::Release);
        true
    }

    pub(crate) fn preload_failed_for_load(&self, load_generation: u64) -> bool {
        self.preload_failed_load_generation.load(Ordering::Acquire) == load_generation
            && self
                .preload_failed_preload_generation
                .load(Ordering::Acquire)
                == self.preload_generation.load(Ordering::Acquire)
    }

    pub(crate) fn clear_preload_failure(&self) {
        self.preload_failed_load_generation
            .store(u64::MAX, Ordering::Release);
        self.preload_failed_preload_generation
            .store(0, Ordering::Release);
        self.preload_failed_entry_id
            .store(NO_QUEUE_ENTRY_ID, Ordering::Release);
    }

    pub(crate) fn clear_preload_failure_if_next_changed(
        &self,
        next_entry_id: Option<i64>,
    ) -> Option<i64> {
        let _publication = self.preload_publication.lock();
        if self.preload_failed_load_generation.load(Ordering::Acquire) != u64::MAX
            && decode_queue_entry_id(self.preload_failed_entry_id.load(Ordering::Acquire))
                != next_entry_id
        {
            let failed_entry =
                decode_queue_entry_id(self.preload_failed_entry_id.load(Ordering::Acquire));
            self.preload_failed_load_generation
                .store(u64::MAX, Ordering::Release);
            self.preload_failed_preload_generation
                .store(0, Ordering::Release);
            self.preload_failed_entry_id
                .store(NO_QUEUE_ENTRY_ID, Ordering::Release);
            return failed_entry;
        }
        None
    }

    pub(crate) fn failed_preload_entry_for_load(&self, load_generation: u64) -> Option<i64> {
        if !self.preload_failed_for_load(load_generation) {
            return None;
        }
        decode_queue_entry_id(self.preload_failed_entry_id.load(Ordering::Acquire))
    }

    pub(crate) fn report_preload_failure(
        &self,
        load_generation: u64,
        preload_generation: u64,
        entry_id: Option<i64>,
    ) {
        let _publication = self.preload_publication.lock();
        self.report_preload_failure_locked(load_generation, preload_generation, entry_id);
    }

    pub(crate) fn report_preload_failure_locked(
        &self,
        load_generation: u64,
        preload_generation: u64,
        entry_id: Option<i64>,
    ) {
        self.suppress_preload_after_failure_for_generation(
            load_generation,
            preload_generation,
            entry_id,
        );
        if let Some(entry_id) = entry_id {
            *self.preload_failure_entry.lock() = Some((entry_id, preload_generation));
            self.event_flags
                .fetch_or(EVENT_PRELOAD_FAILED, Ordering::Release);
        }
    }

    pub(crate) fn suppress_preload_after_failure(
        &self,
        load_generation: u64,
        entry_id: Option<i64>,
    ) {
        self.suppress_preload_after_failure_for_generation(
            load_generation,
            self.preload_generation.load(Ordering::Acquire),
            entry_id,
        );
    }

    pub(crate) fn suppress_preload_after_failure_for_generation(
        &self,
        load_generation: u64,
        preload_generation: u64,
        entry_id: Option<i64>,
    ) {
        self.needs_preload.store(false, Ordering::Release);
        self.preload_failed_entry_id
            .store(encode_queue_entry_id(entry_id), Ordering::Relaxed);
        self.preload_failed_load_generation
            .store(load_generation, Ordering::Release);
        self.preload_failed_preload_generation
            .fetch_max(preload_generation, Ordering::AcqRel);
    }

    pub(crate) fn take_preload_failure_entry(&self) -> Option<(i64, u64)> {
        self.preload_failure_entry.lock().take()
    }

    pub(crate) fn restore_preload_failure_entry(&self, entry: Option<(i64, u64)>) {
        if let Some(entry) = entry {
            let mut pending = self.preload_failure_entry.lock();
            if pending.is_none() {
                *pending = Some(entry);
            }
            self.event_flags
                .fetch_or(EVENT_PRELOAD_FAILED, Ordering::Release);
        }
    }

    pub(crate) fn take_pending_queue_entry_id(&self) -> Option<i64> {
        decode_queue_entry_id(
            self.pending_queue_entry_id
                .swap(NO_QUEUE_ENTRY_ID, Ordering::AcqRel),
        )
    }

    pub fn new() -> Self {
        // Force the monotonic playback clock epoch to initialize here, off the
        // realtime thread, so the first audio-callback read of
        // `playback_phase_time_ms()` does not pay the one-shot `OnceLock` init cost.
        playback_clock_epoch();

        Self {
            state: AtomicPlayerState::new(PlayerState::Stopped),
            stretch: super::stretch::playback::State::default(),
            playback_clock: PlaybackClock::new(),
            sample_rate: AtomicU64::new(44100),
            channels: AtomicU64::new(2),
            total_frames: AtomicU64::new(0),
            spectrum_data: ArcSwap::new(Arc::new(super::spectrum::SpectrumFrame {
                sample_rate: 0,
                data: vec![0.0; super::spectrum::SPECTRUM_BINS],
            })),
            spectrum_wanted: AtomicBool::new(false),
            spectrum_requested_at: AtomicU64::new(0),
            audio_buffer: ArcSwap::new(Arc::new(Vec::new())),
            audio_buffer_reservation: ArcSwapOption::empty(),
            streaming_v2_rt: ArcSwapOption::empty(),
            streaming_v2_enabled: AtomicBool::new(false),
            streaming_pending_v2_rt: ArcSwapOption::empty(),
            streaming_pending_ready: AtomicBool::new(false),
            streaming_swap_requested: AtomicBool::new(false),
            streaming_promote_requested: AtomicBool::new(false),
            streaming_promote_outcome: AtomicU64::new(OUTCOME_IDLE),
            streaming_promote_generation: AtomicU64::new(0),
            manual_next_promote_requested_count: AtomicU64::new(0),
            manual_next_promote_activated_count: AtomicU64::new(0),
            manual_next_promote_abandoned_count: AtomicU64::new(0),
            manual_next_promote_seen_count: AtomicU64::new(0),
            manual_next_promote_waiting_count: AtomicU64::new(0),
            manual_next_ready_count: AtomicU64::new(0),
            manual_next_unavailable_count: AtomicU64::new(0),
            legacy_decode_disabled_count: AtomicU64::new(0),
            legacy_decode_scheme_fallback_count: AtomicU64::new(0),
            streaming_pending_abandon_generation: AtomicU64::new(0),
            streaming_pending_total_frames: AtomicU64::new(0),
            streaming_pending_generation: AtomicU64::new(0),
            streaming_pending_channels: AtomicU64::new(0),
            streaming_active: AtomicBool::new(false),
            streaming_decode_finished: AtomicBool::new(false),
            streaming_first_chunk_ms: AtomicU64::new(0),
            streaming_ready_sent_ms: AtomicU64::new(0),
            streaming_ready_ms: AtomicU64::new(0),
            streaming_finished_ms: AtomicU64::new(0),
            exclusive_mode: AtomicBool::new(false),
            settings_runtime: super::settings_runtime::RuntimeSettingsState::default(),
            prefer_default_output_config: AtomicBool::new(false),
            device_id: std::sync::atomic::AtomicI64::new(-1),
            volume: std::sync::atomic::AtomicU64::new(1_000_000),
            file_path: RwLock::new(None),
            cache_writes: parking_lot::RwLock::new(()),
            eq_type: RwLock::new("IIR".to_string()),
            noise_shaper_curve: RwLock::new(NoiseShaperCurve::Lipshitz5),

            pending_buffer: ArcSwapOption::empty(),
            pending_buffer_reservation: ArcSwapOption::empty(),
            pending_total_frames: AtomicU64::new(0),
            pending_sample_rate: AtomicU64::new(44100),
            pending_channels: AtomicU64::new(2),
            pending_file_path: RwLock::new(None),
            pending_queue_entry_id: AtomicI64::new(NO_QUEUE_ENTRY_ID),
            needs_preload: AtomicBool::new(false),
            queue_preload_disabled: AtomicBool::new(false),
            pending_ready: AtomicBool::new(false),
            dsp_reset_pending: AtomicBool::new(false),
            cancel_preload_signal: AtomicBool::new(false),
            pending_target_gain_db: std::sync::atomic::AtomicU64::new(0_f64.to_bits()),

            gapless_swap_pending: AtomicBool::new(false),

            is_loading: AtomicBool::new(false),
            load_progress: AtomicU64::new(0),
            load_error: RwLock::new(None),
            load_error_count: AtomicU64::new(0),
            last_decode_duration_ms: AtomicU64::new(0),
            last_decode_input_frames: AtomicU64::new(0),
            last_decode_output_samples: AtomicU64::new(0),
            last_decode_chunk_count: AtomicU64::new(0),
            last_decode_throughput_frames_per_sec: AtomicU64::new(0),
            load_request_started_ms: AtomicU64::new(0),
            load_request_returned_ms: AtomicU64::new(0),
            decode_started_ms: AtomicU64::new(0),
            decode_finished_ms: AtomicU64::new(0),
            loudness_started_ms: AtomicU64::new(0),
            loudness_finished_ms: AtomicU64::new(0),
            background_loudness_started_ms: AtomicU64::new(0),
            background_loudness_finished_ms: AtomicU64::new(0),
            background_loudness_applied_ms: AtomicU64::new(0),
            load_complete_applied_ms: AtomicU64::new(0),
            output_prepare_started_ms: AtomicU64::new(0),
            output_prepare_finished_ms: AtomicU64::new(0),
            stream_build_started_ms: AtomicU64::new(0),
            stream_build_finished_ms: AtomicU64::new(0),
            stream_play_returned_ms: AtomicU64::new(0),
            stream_play_generation: AtomicU64::new(0),
            seek_phase_generation: AtomicU64::new(0),
            seek_revision: AtomicU64::new(0),
            seek_request_started_ms: AtomicU64::new(0),
            seek_request_returned_ms: AtomicU64::new(0),
            seek_generation_applied_ms: AtomicU64::new(0),
            seek_decoder_open_started_ms: AtomicU64::new(0),
            seek_decoder_open_finished_ms: AtomicU64::new(0),
            seek_decoder_seek_started_ms: AtomicU64::new(0),
            seek_decoder_seek_finished_ms: AtomicU64::new(0),
            seek_first_chunk_ms: AtomicU64::new(0),
            seek_ready_sent_ms: AtomicU64::new(0),
            seek_ready_ms: AtomicU64::new(0),
            seek_first_position_advanced_ms: AtomicU64::new(0),
            streaming_ready_play_requested_ms: AtomicU64::new(0),
            streaming_ready_play_completed_ms: AtomicU64::new(0),
            streaming_ready_play_start_playback_ms: AtomicU64::new(0),
            streaming_ready_play_skipped_ms: AtomicU64::new(0),
            audio_command_stop_received_ms: AtomicU64::new(0),
            audio_command_stop_completed_ms: AtomicU64::new(0),
            audio_command_stop_for_load_received_ms: AtomicU64::new(0),
            audio_command_stop_for_load_completed_ms: AtomicU64::new(0),
            audio_command_streaming_ready_received_ms: AtomicU64::new(0),
            audio_command_streaming_ready_completed_ms: AtomicU64::new(0),
            audio_command_ensure_progress_received_ms: AtomicU64::new(0),
            audio_command_ensure_progress_completed_ms: AtomicU64::new(0),
            playback_recovery_requested_ms: AtomicU64::new(0),
            playback_recovery_count: AtomicU64::new(0),
            audio_command_received_count: AtomicU64::new(0),
            audio_command_completed_count: AtomicU64::new(0),
            audio_command_last_received_code: AtomicU64::new(0),
            audio_command_last_completed_code: AtomicU64::new(0),
            output: RwLock::new(None),
            active_stream_source_sample_rate: AtomicU64::new(0),
            active_stream_output_sample_rate: AtomicU64::new(0),
            active_stream_source_channels: AtomicU64::new(0),
            active_stream_channels: AtomicU64::new(0),
            active_stream_device_id: std::sync::atomic::AtomicI64::new(-1),
            active_stream_exclusive_mode: AtomicBool::new(false),
            active_stream_requested_device_id: std::sync::atomic::AtomicI64::new(-1),
            active_stream_requested_exclusive_mode: AtomicBool::new(false),
            active_stream_prefer_default_output_config: AtomicBool::new(false),
            active_stream_running: AtomicBool::new(false),
            parked_output_stream_count: AtomicU64::new(0),
            parked_output_stream_release_count: AtomicU64::new(0),
            output_negotiation_cache_hit_count: AtomicU64::new(0),
            output_negotiation_cache_miss_count: AtomicU64::new(0),
            output_callback_activity_count: AtomicU64::new(0),
            output_callback_after_play_ms: AtomicU64::new(0),
            output_callback_silenced_inactive_count: AtomicU64::new(0),
            output_callback_silenced_loading_count: AtomicU64::new(0),
            output_callback_silenced_stream_mismatch_count: AtomicU64::new(0),
            first_callback_after_play_ms: AtomicU64::new(0),
            first_position_advanced_ms: AtomicU64::new(0),
            playback_progress_generation: AtomicU64::new(0),
            decode_budget_rejection_count: AtomicU64::new(0),
            audio_underrun_count: AtomicU64::new(0),
            dsp_stage_error_count: AtomicU64::new(0),
            audio_underrun_silence_frames: AtomicU64::new(0),
            audio_buffer_output_shortfall_count: AtomicU64::new(0),
            audio_buffer_output_shortfall_frames: AtomicU64::new(0),
            streaming_output_shortfall_count: AtomicU64::new(0),
            streaming_output_shortfall_frames: AtomicU64::new(0),
            ws_spectrum_event_count: AtomicU64::new(0),
            ws_position_event_count: AtomicU64::new(0),

            event_flags: std::sync::atomic::AtomicU32::new(0),
            playback_end_count: AtomicU64::new(0),
            current_track_path: RwLock::new(None),
            current_queue_entry_id: AtomicI64::new(NO_QUEUE_ENTRY_ID),
            repeat_mode: AtomicU8::new(RepeatMode::Off as u8),
            shuffle_mode: AtomicU8::new(ShuffleMode::Off as u8),

            track_metadata: RwLock::new(crate::decoder::TrackMetadata::default()),
            pending_metadata: RwLock::new(None),
            current_cached_loudness: RwLock::new(None),
            pending_cached_loudness: RwLock::new(None),
            load_generation: AtomicU64::new(0),
            preload_generation: AtomicU64::new(0),
            preload_inflight_generation: AtomicU64::new(0),
            preload_failed_load_generation: AtomicU64::new(u64::MAX),
            preload_failed_preload_generation: AtomicU64::new(0),
            preload_failed_entry_id: AtomicI64::new(NO_QUEUE_ENTRY_ID),
            preload_failure_entry: Mutex::new(None),
            preload_claim: AtomicU8::new(PRELOAD_STAGED),
            preload_publication: parking_lot::Mutex::new(()),
            load_publication: parking_lot::Mutex::new(()),
            output_bits: std::sync::atomic::AtomicU32::new(24), // Default 24-bit
            resample_quality: AtomicU8::new(resample_quality_to_u8(ResampleQuality::default())),
            dsp_needs_rebuild: AtomicBool::new(false),
            pending_dsp_chain: ArrayQueue::new(1),
            retired_resources: ArrayQueue::new(256),
            retired_resource_drop_in_rt_count: AtomicU64::new(0),
            #[cfg(test)]
            before_publish_hooks: parking_lot::Mutex::new(Vec::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_before_publish(
        &self,
        point: PublishPoint,
        hook: impl FnOnce() + Send + 'static,
    ) {
        self.before_publish_hooks
            .lock()
            .push((point, Box::new(hook)));
    }

    #[cfg(test)]
    pub(crate) fn before_publish(&self, point: PublishPoint) {
        let hook = {
            let mut hooks = self.before_publish_hooks.lock();
            hooks
                .iter()
                .position(|(registered, _)| *registered == point)
                .map(|index| hooks.swap_remove(index).1)
        };
        if let Some(hook) = hook {
            hook();
        }
    }

    pub fn set_resample_quality(&self, quality: ResampleQuality) {
        self.resample_quality
            .store(resample_quality_to_u8(quality), Ordering::Release);
    }

    pub fn resample_quality(&self) -> ResampleQuality {
        resample_quality_from_u8(self.resample_quality.load(Ordering::Acquire))
    }

    /// Hand a heap-backed resource to the non-realtime drop queue.
    ///
    /// Safe to call from the audio callback: pushing is wait-free and never
    /// allocates. If the queue is momentarily full the resource is dropped in
    /// place as a last resort and counted via `retired_resource_drop_in_rt_count`.
    pub(crate) fn retire_audio_resource(&self, resource: RetiredAudioResource) {
        if self.retired_resources.push(resource).is_err() {
            // The rejected resource drops here (on the realtime thread) as the
            // `Err` payload of `push` goes out of scope — last-resort fallback.
            self.retired_resource_drop_in_rt_count
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn publish_streaming_v2_rt(
        &self,
        rt: Option<Arc<super::streaming::rt_view::StreamingRtView>>,
    ) {
        if let Some(displaced) = self.streaming_v2_rt.swap(rt) {
            let mut resource = RetiredAudioResource::StreamingRtView(displaced);
            for _ in 0..1000 {
                match self.retired_resources.push(resource) {
                    Ok(()) => return,
                    Err(returned) => {
                        resource = returned;
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
            }
            log::warn!(
                "retired-resource queue full for >1s; dropping displaced streaming RT view on writer thread"
            );
        }
    }

    /// Publish a new decoded audio buffer from a **non-realtime** thread.
    ///
    /// Swaps the buffer in and routes the displaced `Arc` through the retire
    /// queue instead of dropping it: a concurrently-running audio callback may
    /// still hold an ArcSwap guard on the old buffer, and dropping the
    /// displaced reference here could make that RT-held guard the last owner
    /// of a potentially huge sample `Vec`, deallocating it on the audio
    /// thread. The queue keeps the `Arc` alive until
    /// [`Self::drain_retired_audio_resources`] observes the sole reference.
    ///
    /// If the queue stays full past a bounded retry window (drainers run at
    /// least every 500 ms), the displaced buffer drops here on the writer
    /// thread as a last resort — never on the RT side by this call.
    pub fn publish_audio_buffer(&self, samples: Arc<Vec<f64>>) {
        self.publish_audio_buffer_with_reservation(samples, None);
    }

    pub(crate) fn publish_audio_buffer_with_reservation(
        &self,
        samples: Arc<Vec<f64>>,
        reservation: Option<Arc<DecodedMemoryLease>>,
    ) {
        let mut displaced = self.audio_buffer.swap(samples);
        let mut displaced_reservation = self.audio_buffer_reservation.swap(reservation);
        for _ in 0..1000 {
            match self.retired_resources.push(RetiredAudioResource::Buffer {
                samples: displaced,
                reservation: displaced_reservation,
            }) {
                Ok(()) => return,
                Err(RetiredAudioResource::Buffer {
                    samples,
                    reservation,
                }) => {
                    displaced = samples;
                    displaced_reservation = reservation;
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(_) => unreachable!("push rejects the pushed Buffer variant"),
            }
        }
        log::warn!(
            "retired-resource queue full for >1s; dropping displaced audio buffer on writer thread"
        );
    }

    /// Drain every resource retired by the audio callback. Call only from a
    /// non-realtime thread (the audio command loop).
    ///
    /// Buffers, DSP chains, windows, and realtime views are dropped here off the
    /// realtime thread.
    pub fn drain_retired_audio_resources(&self) {
        let mut deferred_buffers: Vec<RetiredAudioBuffer> = Vec::new();
        let mut deferred_rt_views = Vec::new();
        while let Some(resource) = self.retired_resources.pop() {
            match resource {
                RetiredAudioResource::Buffer {
                    samples,
                    reservation,
                } => {
                    // A callback that overlapped the displacing swap may still
                    // hold an ArcSwap guard on this buffer; dropping our
                    // reference now would make that RT-held guard the last
                    // owner. The buffer is already out of `audio_buffer`, so
                    // its count can only shrink — defer until we are the sole
                    // holder, then it drops here off the RT thread.
                    if Arc::strong_count(&samples) > 1 {
                        deferred_buffers.push((samples, reservation));
                    }
                }
                // DSP chains were swapped out by the RT thread itself; no
                // cross-thread guard can outlive that swap. Drop here.
                RetiredAudioResource::Chain(chain) => drop(chain),
                RetiredAudioResource::Window(window) => drop(window),
                RetiredAudioResource::StreamingRtView(rt) => {
                    if Arc::strong_count(&rt) > 1 {
                        log::debug!(
                            "retired rt defer (count {}) gen {}",
                            Arc::strong_count(&rt),
                            rt.identity().generation
                        );
                        deferred_rt_views.push(rt);
                    } else {
                        log::debug!("retired rt drop (gen {})", rt.identity().generation);
                    }
                }
            }
        }
        for (samples, reservation) in deferred_buffers {
            if self
                .retired_resources
                .push(RetiredAudioResource::Buffer {
                    samples,
                    reservation,
                })
                .is_err()
            {
                // Queue refilled behind us; dropping here is still off-RT.
                log::warn!("retired-resource queue full while re-parking a guarded buffer");
            }
        }
        for rt in deferred_rt_views {
            if self
                .retired_resources
                .push(RetiredAudioResource::StreamingRtView(rt))
                .is_err()
            {
                log::warn!("retired-resource queue full while re-parking a guarded RT view");
            }
        }
    }

    pub fn current_time_secs(&self) -> f64 {
        let pos = self.playback_clock.position();
        let sr = self.sample_rate.load(Ordering::Relaxed).max(1);
        if self.state.load() != PlayerState::Playing
            || (self.is_loading.load(Ordering::Acquire)
                && !self.streaming_active.load(Ordering::Acquire))
        {
            return pos as f64 / sr as f64;
        }

        let Some((start_frame, end_frame, anchor_ms, rate)) = self.render_clock_snapshot() else {
            return pos as f64 / sr as f64;
        };
        let generation = self.load_generation.load(Ordering::Acquire);
        if !self.is_seek_phase_generation(generation)
            || end_frame <= start_frame
            || pos < start_frame
        {
            return pos as f64 / sr as f64;
        }

        let elapsed_ms = playback_phase_time_ms().saturating_sub(anchor_ms);
        let elapsed_frames = (elapsed_ms as f64 * sr as f64 * rate / 1000.0) as u64;
        let display_frame = start_frame.saturating_add(elapsed_frames).min(end_frame);
        display_frame as f64 / sr as f64
    }

    #[inline]
    pub fn position_frames(&self) -> u64 {
        self.playback_clock.position()
    }

    pub fn duration_secs(&self) -> f64 {
        let total = self.total_frames.load(Ordering::Relaxed);
        let sr = self.sample_rate.load(Ordering::Relaxed).max(1);
        total as f64 / sr as f64
    }

    pub fn reset_render_clock(&self, frame: u64) {
        self.publish_render_clock(frame, frame, 0, false);
    }

    pub fn mark_render_clock_span(&self, start_frame: u64, end_frame: u64) {
        if end_frame <= start_frame {
            return;
        }
        self.publish_render_clock(start_frame, end_frame, playback_phase_time_ms(), true);
    }

    fn publish_render_clock(&self, start_frame: u64, end_frame: u64, anchor_ms: u64, valid: bool) {
        self.playback_clock
            .render
            .render_clock_sequence
            .fetch_add(1, Ordering::AcqRel);
        self.playback_clock
            .render
            .render_clock_rate
            .store(self.stretch.rate().to_bits(), Ordering::Relaxed);
        self.playback_clock
            .render
            .render_clock_start_frame
            .store(start_frame, Ordering::Relaxed);
        self.playback_clock
            .render
            .render_clock_end_frame
            .store(end_frame, Ordering::Relaxed);
        self.playback_clock
            .render
            .render_clock_anchor_ms
            .store(anchor_ms, Ordering::Relaxed);
        self.playback_clock
            .render
            .render_clock_valid
            .store(valid, Ordering::Relaxed);
        self.playback_clock
            .render
            .render_clock_sequence
            .fetch_add(1, Ordering::Release);
    }

    fn render_clock_snapshot(&self) -> Option<(u64, u64, u64, f64)> {
        for _ in 0..4 {
            let before = self
                .playback_clock
                .render
                .render_clock_sequence
                .load(Ordering::Acquire);
            if before & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let start_frame = self
                .playback_clock
                .render
                .render_clock_start_frame
                .load(Ordering::Relaxed);
            let end_frame = self
                .playback_clock
                .render
                .render_clock_end_frame
                .load(Ordering::Relaxed);
            let anchor_ms = self
                .playback_clock
                .render
                .render_clock_anchor_ms
                .load(Ordering::Relaxed);
            let valid = self
                .playback_clock
                .render
                .render_clock_valid
                .load(Ordering::Relaxed);
            let rate = f64::from_bits(
                self.playback_clock
                    .render
                    .render_clock_rate
                    .load(Ordering::Relaxed),
            );
            let after = self
                .playback_clock
                .render
                .render_clock_sequence
                .load(Ordering::Acquire);
            if before == after {
                return valid.then_some((start_frame, end_frame, anchor_ms, rate));
            }
        }
        None
    }

    /// Publish an authoritative position change (seek, stop, track load reset)
    /// through the lock-free seek slot so the audio callback can never
    /// clobber it with a stale callback-derived position (M1 fix).
    ///
    /// Protocol (see the `seek_slot_*` field docs): the target is stored with
    /// `Release` *before* the serial bump (`AcqRel`), so a callback whose
    /// `Acquire` serial load observes the bump is guaranteed to read a target
    /// at least as new as this request. `position_frames` is also stored
    /// immediately so UI/state reads reflect the change without waiting for
    /// the next callback. Callback publishes do a pre-store and post-store
    /// serial check; if a seek lands in the tiny check/store window the helper
    /// immediately restores this target. The callback also re-stores the
    /// target on consumption so rendering starts from the authoritative frame.
    ///
    /// Lock-free and allocation-free: safe to call from any thread, including
    /// the audio callback itself (gapless track swap).
    pub(crate) fn begin_gapless_track(&self, after_request: impl FnOnce()) -> u64 {
        let serial = self.playback_clock.request_seek_serial(0);
        after_request();
        // A concurrent user seek has a later serial and remains unconsumed.
        self.playback_clock
            .callback
            .seek_slot_consumed_serial
            .store(serial, Ordering::Release);
        if self
            .playback_clock
            .publish_callback_position_after_precheck(0, serial, || {})
        {
            self.reset_render_clock(0);
        }
        serial
    }

    pub fn request_seek_to_frame(&self, target_frame: u64) {
        self.playback_clock.request_seek(target_frame);
        self.reset_render_clock(target_frame);
    }

    pub fn reset_load_phase_timestamps(&self) {
        self.reset_load_phase_timestamps_inner(true);
    }

    pub fn reset_load_phase_timestamps_for_seek(&self) {
        self.reset_load_phase_timestamps_inner(false);
    }

    fn reset_load_phase_timestamps_inner(&self, clear_seek_phase: bool) {
        if clear_seek_phase {
            self.clear_seek_phase_timestamps();
        }
        self.load_request_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
        self.load_request_returned_ms.store(0, Ordering::Relaxed);
        self.decode_started_ms.store(0, Ordering::Relaxed);
        self.decode_finished_ms.store(0, Ordering::Relaxed);
        self.loudness_started_ms.store(0, Ordering::Relaxed);
        self.loudness_finished_ms.store(0, Ordering::Relaxed);
        self.background_loudness_started_ms
            .store(0, Ordering::Relaxed);
        self.background_loudness_finished_ms
            .store(0, Ordering::Relaxed);
        self.background_loudness_applied_ms
            .store(0, Ordering::Relaxed);
        self.load_complete_applied_ms.store(0, Ordering::Relaxed);
        self.output_prepare_started_ms.store(0, Ordering::Relaxed);
        self.output_prepare_finished_ms.store(0, Ordering::Relaxed);
        self.stream_build_started_ms.store(0, Ordering::Relaxed);
        self.stream_build_finished_ms.store(0, Ordering::Relaxed);
        self.stream_play_returned_ms.store(0, Ordering::Relaxed);
        self.stream_play_generation.store(0, Ordering::Relaxed);
        self.streaming_ready_play_requested_ms
            .store(0, Ordering::Relaxed);
        self.streaming_ready_play_completed_ms
            .store(0, Ordering::Relaxed);
        self.streaming_ready_play_start_playback_ms
            .store(0, Ordering::Relaxed);
        self.streaming_ready_play_skipped_ms
            .store(0, Ordering::Relaxed);
        self.audio_command_ensure_progress_received_ms
            .store(0, Ordering::Relaxed);
        self.audio_command_ensure_progress_completed_ms
            .store(0, Ordering::Relaxed);
        self.playback_recovery_requested_ms
            .store(0, Ordering::Relaxed);
        self.first_callback_after_play_ms
            .store(0, Ordering::Relaxed);
        self.output_callback_after_play_ms
            .store(0, Ordering::Relaxed);
        self.first_position_advanced_ms.store(0, Ordering::Relaxed);
        self.streaming_first_chunk_ms.store(0, Ordering::Relaxed);
        self.streaming_ready_sent_ms.store(0, Ordering::Relaxed);
        self.streaming_ready_ms.store(0, Ordering::Relaxed);
        self.streaming_finished_ms.store(0, Ordering::Relaxed);
    }

    fn clear_seek_phase_timestamps(&self) {
        self.seek_phase_generation.store(0, Ordering::Release);
        self.seek_request_started_ms.store(0, Ordering::Relaxed);
        self.seek_request_returned_ms.store(0, Ordering::Relaxed);
        self.seek_generation_applied_ms.store(0, Ordering::Relaxed);
        self.seek_decoder_open_started_ms
            .store(0, Ordering::Relaxed);
        self.seek_decoder_open_finished_ms
            .store(0, Ordering::Relaxed);
        self.seek_decoder_seek_started_ms
            .store(0, Ordering::Relaxed);
        self.seek_decoder_seek_finished_ms
            .store(0, Ordering::Relaxed);
        self.seek_first_chunk_ms.store(0, Ordering::Relaxed);
        self.seek_ready_sent_ms.store(0, Ordering::Relaxed);
        self.seek_ready_ms.store(0, Ordering::Relaxed);
        self.seek_first_position_advanced_ms
            .store(0, Ordering::Relaxed);
    }

    pub fn reset_streaming_state(&self) {
        self.reset_render_clock(
            self.playback_clock
                .callback
                .position_frames
                .load(Ordering::Relaxed),
        );
        self.streaming_active.store(false, Ordering::Release);
        self.streaming_decode_finished
            .store(false, Ordering::Release);
        self.streaming_first_chunk_ms.store(0, Ordering::Relaxed);
        self.streaming_ready_sent_ms.store(0, Ordering::Relaxed);
        self.streaming_ready_ms.store(0, Ordering::Relaxed);
        self.streaming_finished_ms.store(0, Ordering::Relaxed);
    }

    /// Record a DSP stage failure observed on the audio thread.
    ///
    /// The realtime callback cannot log, allocate, or propagate an error, so a
    /// failed rate change, reset, or process call is counted here and read by
    /// the diagnostics plane off the audio thread.
    pub fn mark_dsp_stage_error(&self) {
        self.dsp_stage_error_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn mark_audio_buffer_output_shortfall(&self, silence_frames: u64) {
        self.audio_buffer_output_shortfall_count
            .fetch_add(1, Ordering::Relaxed);
        self.audio_buffer_output_shortfall_frames
            .fetch_add(silence_frames, Ordering::Relaxed);
    }

    pub fn mark_streaming_output_shortfall(&self, silence_frames: u64) {
        self.streaming_output_shortfall_count
            .fetch_add(1, Ordering::Relaxed);
        self.streaming_output_shortfall_frames
            .fetch_add(silence_frames, Ordering::Relaxed);
    }

    pub fn mark_load_request_returned(&self) {
        self.load_request_returned_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn reset_seek_phase_timestamps(&self) {
        self.clear_seek_phase_timestamps();
        self.seek_request_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_seek_request_returned(&self) {
        self.seek_request_returned_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_seek_generation_applied(&self, generation: u64) {
        self.seek_phase_generation
            .store(generation, Ordering::Release);
        self.seek_generation_applied_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn is_seek_phase_generation(&self, generation: u64) -> bool {
        generation != 0 && self.seek_phase_generation.load(Ordering::Acquire) == generation
    }

    pub fn mark_seek_decoder_open_started(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.seek_decoder_open_started_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_decoder_open_finished(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.seek_decoder_open_finished_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_decoder_seek_started(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.seek_decoder_seek_started_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_decoder_seek_finished(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.seek_decoder_seek_finished_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_first_chunk(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            let _ = self.seek_first_chunk_ms.compare_exchange(
                0,
                playback_phase_time_ms(),
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    pub fn mark_seek_ready_sent(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.seek_ready_sent_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_seek_ready(&self, generation: u64) {
        if self.is_seek_phase_generation(generation) {
            self.seek_ready_ms
                .store(playback_phase_time_ms(), Ordering::Relaxed);
        }
    }

    pub fn mark_decode_started(&self) {
        self.decode_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_decode_finished(&self) {
        self.decode_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_first_chunk(&self) {
        let _ = self.streaming_first_chunk_ms.compare_exchange(
            0,
            playback_phase_time_ms(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn mark_streaming_ready_sent(&self) {
        self.streaming_ready_sent_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_ready(&self) {
        self.streaming_ready_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_finished(&self) {
        self.streaming_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_loudness_started(&self) {
        self.loudness_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_loudness_finished(&self) {
        self.loudness_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_background_loudness_started(&self) {
        self.background_loudness_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_background_loudness_finished(&self) {
        self.background_loudness_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_background_loudness_applied(&self) {
        self.background_loudness_applied_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_load_complete_applied(&self) {
        self.load_complete_applied_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_output_prepare_started(&self) {
        self.output_prepare_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_output_prepare_finished(&self) {
        self.output_prepare_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_stream_build_started(&self) {
        self.stream_build_started_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_stream_build_finished(&self) {
        self.stream_build_finished_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_stream_play_returned(&self) {
        self.first_callback_after_play_ms
            .store(0, Ordering::Relaxed);
        self.output_callback_after_play_ms
            .store(0, Ordering::Relaxed);
        self.first_position_advanced_ms.store(0, Ordering::Relaxed);
        self.stream_play_returned_ms
            .store(playback_phase_time_ms(), Ordering::Release);
        self.stream_play_generation.store(
            self.load_generation.load(Ordering::Acquire),
            Ordering::Release,
        );
    }

    pub fn mark_streaming_ready_play_requested(&self) {
        self.streaming_ready_play_requested_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_ready_play_completed(&self) {
        self.streaming_ready_play_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_ready_play_start_playback(&self) {
        self.streaming_ready_play_start_playback_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_streaming_ready_play_skipped(&self) {
        self.streaming_ready_play_skipped_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    fn mark_audio_command_received(&self, code: u64) {
        self.audio_command_received_count
            .fetch_add(1, Ordering::Relaxed);
        self.audio_command_last_received_code
            .store(code, Ordering::Relaxed);
    }

    fn mark_audio_command_completed(&self, code: u64) {
        self.audio_command_completed_count
            .fetch_add(1, Ordering::Relaxed);
        self.audio_command_last_completed_code
            .store(code, Ordering::Relaxed);
    }

    pub fn mark_audio_command_stop_received(&self) {
        self.mark_audio_command_received(AUDIO_COMMAND_CODE_STOP);
        self.audio_command_stop_received_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_stop_completed(&self) {
        self.mark_audio_command_completed(AUDIO_COMMAND_CODE_STOP);
        self.audio_command_stop_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_stop_for_load_received(&self) {
        self.mark_audio_command_received(AUDIO_COMMAND_CODE_STOP_FOR_LOAD);
        self.audio_command_stop_for_load_received_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_stop_for_load_completed(&self) {
        self.mark_audio_command_completed(AUDIO_COMMAND_CODE_STOP_FOR_LOAD);
        self.audio_command_stop_for_load_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_streaming_ready_received(&self) {
        self.mark_audio_command_received(AUDIO_COMMAND_CODE_STREAMING_LOAD_READY);
        self.audio_command_streaming_ready_received_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_streaming_ready_completed(&self) {
        self.mark_audio_command_completed(AUDIO_COMMAND_CODE_STREAMING_LOAD_READY);
        self.audio_command_streaming_ready_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_ensure_progress_received(&self) {
        self.mark_audio_command_received(AUDIO_COMMAND_CODE_ENSURE_PLAYBACK_PROGRESS);
        self.audio_command_ensure_progress_received_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_audio_command_ensure_progress_completed(&self) {
        self.mark_audio_command_completed(AUDIO_COMMAND_CODE_ENSURE_PLAYBACK_PROGRESS);
        self.audio_command_ensure_progress_completed_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_playback_recovery_requested(&self) {
        self.playback_recovery_count.fetch_add(1, Ordering::Relaxed);
        self.playback_recovery_requested_ms
            .store(playback_phase_time_ms(), Ordering::Relaxed);
    }

    pub fn mark_active_output_stream(
        &self,
        source_sample_rate: u32,
        output_sample_rate: u32,
        source_channels: usize,
        output_channels: usize,
    ) {
        self.mark_active_output_stream_with_settings(
            source_sample_rate,
            output_sample_rate,
            source_channels,
            output_channels,
            super::settings_runtime::OutputSettingsRequest {
                revision: 0,
                device_id: usize::try_from(self.device_id.load(Ordering::Relaxed)).ok(),
                exclusive_mode: self.exclusive_mode.load(Ordering::Relaxed),
            },
        );
    }

    pub(super) fn mark_active_output_stream_with_settings(
        &self,
        source_sample_rate: u32,
        output_sample_rate: u32,
        source_channels: usize,
        output_channels: usize,
        output_settings: super::settings_runtime::OutputSettingsRequest,
    ) {
        self.active_stream_source_sample_rate
            .store(u64::from(source_sample_rate), Ordering::Release);
        self.active_stream_output_sample_rate
            .store(u64::from(output_sample_rate), Ordering::Release);
        self.active_stream_source_channels
            .store(source_channels as u64, Ordering::Release);
        self.active_stream_channels
            .store(output_channels as u64, Ordering::Release);
        self.active_stream_device_id.store(
            output_settings.device_id.map(|id| id as i64).unwrap_or(-1),
            Ordering::Release,
        );
        self.active_stream_exclusive_mode
            .store(output_settings.exclusive_mode, Ordering::Release);
        self.accept_active_output_request(output_settings);
        self.active_stream_prefer_default_output_config.store(
            self.prefer_default_output_config.load(Ordering::Relaxed),
            Ordering::Release,
        );
        self.active_stream_running.store(true, Ordering::Release);
    }

    /// Bind an accepted fallback to the request that opened it. Actual device
    /// and mode remain in the output readback; later edits still invalidate it.
    pub(super) fn accept_active_output_request(
        &self,
        request: super::settings_runtime::OutputSettingsRequest,
    ) {
        self.active_stream_requested_device_id.store(
            request.device_id.map(|id| id as i64).unwrap_or(-1),
            Ordering::Release,
        );
        self.active_stream_requested_exclusive_mode
            .store(request.exclusive_mode, Ordering::Release);
    }

    /// Publish a complete accepted format on the output control thread.
    pub(crate) fn publish_output(&self, output: Option<OutputInfo>) {
        let mut current = self.output.write();
        if *current == output {
            return;
        }
        *current = output;
        drop(current);
        self.event_flags
            .fetch_or(EVENT_OUTPUT_CHANGED, Ordering::Release);
    }

    pub fn clear_active_output_stream(&self) {
        self.publish_output(None);
        self.active_stream_source_sample_rate
            .store(0, Ordering::Release);
        self.active_stream_output_sample_rate
            .store(0, Ordering::Release);
        self.active_stream_source_channels
            .store(0, Ordering::Release);
        self.active_stream_channels.store(0, Ordering::Release);
        self.active_stream_device_id.store(-1, Ordering::Release);
        self.active_stream_exclusive_mode
            .store(false, Ordering::Release);
        self.active_stream_requested_device_id
            .store(-1, Ordering::Release);
        self.active_stream_requested_exclusive_mode
            .store(false, Ordering::Release);
        self.active_stream_prefer_default_output_config
            .store(false, Ordering::Release);
        self.active_stream_running.store(false, Ordering::Release);
    }

    /// Arm a manual promote of the pending v2 preload for `generation`.
    ///
    /// Runs on the control thread and only publishes a request: the swap itself
    /// belongs to the callback, which already owns window-reader retirement and
    /// the track-boundary position reset. Routing this through the audio command
    /// lane would make the caller block a thread the command handler needs, so
    /// the handshake is two atomics plus the existing swap synchronisation.
    ///
    /// Returns `false` when the request cannot be served; the caller must then
    /// fall back immediately instead of waiting.
    pub(crate) fn arm_manual_promote(&self, generation: u64) -> bool {
        self.manual_next_promote_requested_count
            .fetch_add(1, Ordering::Relaxed);
        let servable = self.load_generation.load(Ordering::Acquire) == generation
            && self.state.load() == PlayerState::Playing
            && self.streaming_pending_generation.load(Ordering::Acquire) == generation;
        if !servable {
            self.manual_next_promote_abandoned_count
                .fetch_add(1, Ordering::Relaxed);
            self.streaming_promote_outcome
                .store(OUTCOME_ABANDONED, Ordering::Release);
            self.streaming_promote_requested
                .store(false, Ordering::Release);
            return false;
        }
        self.streaming_promote_generation
            .store(generation, Ordering::Release);
        self.streaming_promote_outcome
            .store(OUTCOME_PENDING, Ordering::Release);
        self.streaming_promote_requested
            .store(true, Ordering::Release);
        true
    }

    /// Disarm a promote the caller gave up on. Never leaves a request armed: the
    /// callback would otherwise swap on a load that already moved on.
    pub(crate) fn disarm_manual_promote(&self) {
        self.streaming_promote_requested
            .store(false, Ordering::Release);
        if self.streaming_promote_outcome.load(Ordering::Acquire) == OUTCOME_PENDING {
            self.streaming_promote_outcome
                .store(OUTCOME_ABANDONED, Ordering::Release);
        }
    }

    pub fn publish_output_negotiation_counts(&self, hits: u64, misses: u64) {
        self.output_negotiation_cache_hit_count
            .store(hits, Ordering::Relaxed);
        self.output_negotiation_cache_miss_count
            .store(misses, Ordering::Relaxed);
    }

    pub fn set_parked_output_stream_count(&self, count: usize) {
        self.parked_output_stream_count
            .store(count as u64, Ordering::Release);
    }

    pub fn mark_parked_output_streams_released(&self, count: usize) {
        self.parked_output_stream_count.store(0, Ordering::Release);
        self.parked_output_stream_release_count
            .fetch_add(count as u64, Ordering::Relaxed);
    }

    pub fn mark_active_output_stream_running(&self) {
        self.active_stream_running.store(true, Ordering::Release);
    }

    pub fn mark_active_output_stream_paused(&self) {
        self.active_stream_running.store(false, Ordering::Release);
    }

    pub fn active_output_stream_matches_current(&self) -> bool {
        self.active_stream_source_sample_rate
            .load(Ordering::Acquire)
            == self.sample_rate.load(Ordering::Relaxed)
            && self.active_stream_source_channels.load(Ordering::Acquire)
                == self.channels.load(Ordering::Relaxed)
            && self
                .active_stream_requested_device_id
                .load(Ordering::Acquire)
                == self.device_id.load(Ordering::Relaxed)
            && self
                .active_stream_requested_exclusive_mode
                .load(Ordering::Acquire)
                == self.exclusive_mode.load(Ordering::Relaxed)
            && self
                .active_stream_prefer_default_output_config
                .load(Ordering::Acquire)
                == self.prefer_default_output_config.load(Ordering::Relaxed)
    }

    pub(crate) fn request_spectrum(&self) {
        self.spectrum_requested_at
            .store(playback_phase_time_ms(), Ordering::Release);
        self.spectrum_wanted.store(true, Ordering::Release);
    }

    pub(crate) fn preload_in_progress(&self) -> bool {
        let generation = self.preload_inflight_generation.load(Ordering::Acquire);
        generation != 0 && generation == self.preload_generation.load(Ordering::Acquire)
    }

    pub fn mark_output_callback_activity(&self) {
        self.output_callback_activity_count
            .fetch_add(1, Ordering::Relaxed);
        if !self.current_generation_stream_play_returned()
            || self.output_callback_after_play_ms.load(Ordering::Relaxed) != 0
        {
            return;
        }

        let _ = self.output_callback_after_play_ms.compare_exchange(
            0,
            playback_phase_time_ms(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn mark_output_callback_silenced_inactive(&self) {
        self.output_callback_silenced_inactive_count
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn mark_output_callback_silenced_loading(&self) {
        self.output_callback_silenced_loading_count
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn mark_output_callback_silenced_stream_mismatch(&self) {
        self.output_callback_silenced_stream_mismatch_count
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn output_callback_observed_after_current_play(&self) -> bool {
        self.current_generation_stream_play_returned()
            && self.output_callback_after_play_ms.load(Ordering::Acquire) != 0
    }

    pub fn mark_first_callback_after_play(&self) {
        if !self.current_generation_stream_play_returned()
            || self.first_callback_after_play_ms.load(Ordering::Relaxed) != 0
        {
            return;
        }

        let _ = self.first_callback_after_play_ms.compare_exchange(
            0,
            playback_phase_time_ms(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.mark_playback_progress_generation();
    }

    pub fn mark_first_position_advanced_after_play(&self) {
        if !self.current_generation_stream_play_returned() {
            return;
        }

        self.mark_seek_first_position_advanced();
        if self.first_position_advanced_ms.load(Ordering::Relaxed) != 0 {
            return;
        }
        let _ = self.first_position_advanced_ms.compare_exchange(
            0,
            playback_phase_time_ms(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.mark_playback_progress_generation();
    }

    fn mark_seek_first_position_advanced(&self) {
        let generation = self.load_generation.load(Ordering::Acquire);
        if !self.is_seek_phase_generation(generation) {
            return;
        }
        let _ = self.seek_first_position_advanced_ms.compare_exchange(
            0,
            playback_phase_time_ms(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    fn current_generation_stream_play_returned(&self) -> bool {
        let generation = self.load_generation.load(Ordering::Acquire);
        if generation == 0 {
            return false;
        }
        self.stream_play_generation.load(Ordering::Acquire) == generation
            && self.stream_play_returned_ms.load(Ordering::Acquire) != 0
    }

    fn mark_playback_progress_generation(&self) {
        let generation = self.load_generation.load(Ordering::Acquire);
        if generation == 0 {
            return;
        }
        if self.playback_progress_generation.load(Ordering::Relaxed) != generation {
            self.playback_progress_generation
                .store(generation, Ordering::Release);
        }
    }

    pub fn repeat_mode(&self) -> RepeatMode {
        RepeatMode::from_u8(self.repeat_mode.load(Ordering::Acquire))
    }

    pub fn set_repeat_mode(&self, mode: RepeatMode) {
        self.repeat_mode.store(mode as u8, Ordering::Release);
    }

    pub fn shuffle_mode(&self) -> ShuffleMode {
        ShuffleMode::from_u8(self.shuffle_mode.load(Ordering::Acquire))
    }

    pub fn set_shuffle_mode(&self, mode: ShuffleMode) {
        self.shuffle_mode.store(mode as u8, Ordering::Release);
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

impl Default for SharedState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_snapshot_changes_are_complete_and_invalidate_only_on_change() {
        let shared = SharedState::new();
        assert!(shared.output.read().is_none());
        shared.clear_active_output_stream();
        assert_eq!(shared.event_flags.swap(0, Ordering::AcqRel), 0);

        let output = OutputInfo {
            device_name: "Accepted DAC".to_string(),
            sample_rate: 96_000,
            channels: 6,
            sample_format: "24 位整数".to_string(),
            bits_per_sample: 24,
            exclusive_mode: true,
        };
        shared.publish_output(Some(output.clone()));
        assert_eq!(*shared.output.read(), Some(output.clone()));
        assert_eq!(
            shared.event_flags.swap(0, Ordering::AcqRel),
            EVENT_OUTPUT_CHANGED
        );
        shared.publish_output(Some(output.clone()));
        assert_eq!(shared.event_flags.swap(0, Ordering::AcqRel), 0);

        shared.mark_active_output_stream_paused();
        shared.state.store(PlayerState::Paused);
        assert_eq!(*shared.output.read(), Some(output.clone()));
        shared.state.store(PlayerState::Stopped);
        assert_eq!(*shared.output.read(), Some(output));
        assert_eq!(shared.event_flags.swap(0, Ordering::AcqRel), 0);

        shared.clear_active_output_stream();
        assert!(shared.output.read().is_none());
        assert_eq!(
            shared.event_flags.swap(0, Ordering::AcqRel),
            EVENT_OUTPUT_CHANGED
        );
        shared.clear_active_output_stream();
        assert_eq!(shared.event_flags.swap(0, Ordering::AcqRel), 0);
    }

    #[test]
    fn repeat_mode_parses_and_round_trips_atomic_value() {
        assert_eq!(RepeatMode::parse("off"), Some(RepeatMode::Off));
        assert_eq!(RepeatMode::parse("one"), Some(RepeatMode::One));
        assert_eq!(RepeatMode::parse("all"), Some(RepeatMode::All));
        assert_eq!(RepeatMode::parse("bogus"), None);
        assert_eq!(RepeatMode::from_u8(99), RepeatMode::Off);
        assert_eq!(RepeatMode::All.as_str(), "all");

        let shared = SharedState::new();
        shared.set_repeat_mode(RepeatMode::One);
        assert_eq!(shared.repeat_mode(), RepeatMode::One);
    }

    #[test]
    fn shuffle_mode_parses_and_round_trips_atomic_value() {
        assert_eq!(ShuffleMode::parse("off"), Some(ShuffleMode::Off));
        assert_eq!(ShuffleMode::parse("on"), Some(ShuffleMode::On));
        assert_eq!(ShuffleMode::parse("heartbeat"), None);
        assert_eq!(ShuffleMode::parse("bogus"), None);
        assert_eq!(ShuffleMode::from_u8(99), ShuffleMode::Off);
        assert_eq!(ShuffleMode::from_u8(2), ShuffleMode::Off);
        assert_eq!(ShuffleMode::On.as_str(), "on");

        let shared = SharedState::new();
        shared.set_shuffle_mode(ShuffleMode::On);
        assert_eq!(shared.shuffle_mode(), ShuffleMode::On);
    }

    #[test]
    fn load_phase_reset_clears_previous_timestamps() {
        let shared = SharedState::new();
        shared.mark_decode_started();
        shared.mark_output_prepare_started();
        shared.mark_streaming_first_chunk();
        shared.mark_stream_play_returned();
        shared.mark_audio_command_ensure_progress_received();
        shared.mark_audio_command_ensure_progress_completed();
        shared.mark_playback_recovery_requested();
        shared.reset_seek_phase_timestamps();
        shared.mark_seek_generation_applied(7);
        shared.mark_seek_decoder_open_started(7);
        shared.mark_seek_first_chunk(7);

        shared.reset_load_phase_timestamps();

        assert!(shared.load_request_started_ms.load(Ordering::Relaxed) > 0);
        assert_eq!(shared.decode_started_ms.load(Ordering::Relaxed), 0);
        assert_eq!(shared.output_prepare_started_ms.load(Ordering::Relaxed), 0);
        assert_eq!(shared.streaming_first_chunk_ms.load(Ordering::Relaxed), 0);
        assert_eq!(shared.stream_play_returned_ms.load(Ordering::Relaxed), 0);
        assert_eq!(
            shared.output_callback_after_play_ms.load(Ordering::Relaxed),
            0
        );
        assert_eq!(shared.first_position_advanced_ms.load(Ordering::Relaxed), 0);
        assert_eq!(
            shared
                .audio_command_ensure_progress_received_ms
                .load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            shared
                .audio_command_ensure_progress_completed_ms
                .load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            shared
                .playback_recovery_requested_ms
                .load(Ordering::Relaxed),
            0
        );
        assert_eq!(shared.seek_phase_generation.load(Ordering::Acquire), 0);
        assert_eq!(shared.seek_request_started_ms.load(Ordering::Relaxed), 0);
        assert_eq!(
            shared.seek_decoder_open_started_ms.load(Ordering::Relaxed),
            0
        );
        assert_eq!(shared.seek_first_chunk_ms.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn seek_load_phase_reset_preserves_seek_timestamps() {
        let shared = SharedState::new();
        shared.reset_seek_phase_timestamps();
        shared.mark_seek_generation_applied(11);
        shared.mark_seek_decoder_open_started(11);

        let seek_request_started = shared.seek_request_started_ms.load(Ordering::Relaxed);
        let seek_generation_applied = shared.seek_generation_applied_ms.load(Ordering::Relaxed);
        let seek_decoder_open_started = shared.seek_decoder_open_started_ms.load(Ordering::Relaxed);

        shared.mark_decode_started();
        shared.mark_streaming_first_chunk();
        shared.reset_load_phase_timestamps_for_seek();

        assert!(shared.load_request_started_ms.load(Ordering::Relaxed) > 0);
        assert_eq!(shared.decode_started_ms.load(Ordering::Relaxed), 0);
        assert_eq!(shared.streaming_first_chunk_ms.load(Ordering::Relaxed), 0);
        assert_eq!(shared.seek_phase_generation.load(Ordering::Acquire), 11);
        assert_eq!(
            shared.seek_request_started_ms.load(Ordering::Relaxed),
            seek_request_started
        );
        assert_eq!(
            shared.seek_generation_applied_ms.load(Ordering::Relaxed),
            seek_generation_applied
        );
        assert_eq!(
            shared.seek_decoder_open_started_ms.load(Ordering::Relaxed),
            seek_decoder_open_started
        );
    }

    #[test]
    fn first_callback_phase_requires_stream_play_marker() {
        let shared = SharedState::new();
        shared.load_generation.store(3, Ordering::Release);
        shared.mark_first_callback_after_play();
        assert_eq!(
            shared.first_callback_after_play_ms.load(Ordering::Relaxed),
            0
        );

        shared.mark_stream_play_returned();
        shared.mark_first_callback_after_play();
        assert!(shared.first_callback_after_play_ms.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn output_callback_phase_records_callback_before_audio_gate() {
        let shared = SharedState::new();
        shared.load_generation.store(5, Ordering::Release);
        shared.mark_output_callback_activity();
        assert_eq!(
            shared.output_callback_after_play_ms.load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            shared
                .output_callback_activity_count
                .load(Ordering::Relaxed),
            1
        );

        shared.mark_stream_play_returned();
        shared.mark_output_callback_activity();
        assert!(shared.output_callback_after_play_ms.load(Ordering::Relaxed) > 0);
        assert!(shared.output_callback_observed_after_current_play());

        shared.mark_stream_play_returned();
        assert_eq!(
            shared.output_callback_after_play_ms.load(Ordering::Relaxed),
            0
        );
        assert!(!shared.output_callback_observed_after_current_play());
    }

    #[test]
    fn playback_progress_generation_survives_later_play_marker_reset() {
        let shared = SharedState::new();
        shared.load_generation.store(7, Ordering::Release);
        shared.mark_stream_play_returned();
        shared.mark_first_position_advanced_after_play();

        assert_eq!(
            shared.playback_progress_generation.load(Ordering::Acquire),
            7
        );
        assert!(shared.first_position_advanced_ms.load(Ordering::Relaxed) > 0);

        shared.mark_stream_play_returned();

        assert_eq!(shared.first_position_advanced_ms.load(Ordering::Relaxed), 0);
        assert_eq!(
            shared.playback_progress_generation.load(Ordering::Acquire),
            7
        );
    }

    #[test]
    fn seek_phase_records_first_position_after_initial_play_marker_exists() {
        let shared = SharedState::new();
        shared.load_generation.store(7, Ordering::Release);
        shared.mark_stream_play_returned();
        shared.mark_first_position_advanced_after_play();
        assert!(shared.first_position_advanced_ms.load(Ordering::Relaxed) > 0);

        shared.reset_seek_phase_timestamps();
        shared.mark_seek_generation_applied(7);
        shared.mark_first_position_advanced_after_play();

        assert!(
            shared
                .seek_first_position_advanced_ms
                .load(Ordering::Relaxed)
                > 0
        );
    }

    #[test]
    fn seek_phase_current_time_interpolates_within_render_span() {
        let shared = SharedState::new();
        shared.sample_rate.store(1_000, Ordering::Relaxed);
        // Park position_frames at the span start so an interpolated read is
        // distinguishable from the authoritative fallback (0.100).
        shared
            .playback_clock
            .callback
            .position_frames
            .store(100, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);
        shared.load_generation.store(9, Ordering::Release);
        shared.mark_seek_generation_applied(9);
        shared.mark_render_clock_span(100, 110);
        std::thread::sleep(std::time::Duration::from_millis(3));

        let current = shared.current_time_secs();
        assert!(
            current > 0.100,
            "interpolation must advance past the authoritative position (0.100), got {current}"
        );
        assert!(
            (0.100..=0.110).contains(&current),
            "seek display clock should advance within the rendered span, got {current}"
        );
    }

    #[test]
    fn render_clock_display_time_is_monotonic_non_decreasing() {
        let shared = SharedState::new();
        let sample_rate = 1_000u64;
        let start_frame = 100u64;
        let end_frame = 200u64;
        shared.sample_rate.store(sample_rate, Ordering::Relaxed);
        // Park position_frames at the span start so the display value is driven
        // by interpolation, not by the authoritative position fallback.
        shared
            .playback_clock
            .callback
            .position_frames
            .store(start_frame, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);
        shared.load_generation.store(9, Ordering::Release);
        shared.mark_seek_generation_applied(9);
        shared.mark_render_clock_span(start_frame, end_frame);
        let lower = start_frame as f64 / sample_rate as f64;
        let upper = end_frame as f64 / sample_rate as f64;

        let mut previous = shared.current_time_secs();
        assert!(
            (lower..=upper).contains(&previous),
            "first display time {previous} should fall within [{lower}, {upper}]"
        );

        let mut advanced_strictly_between = false;
        for _ in 0..50 {
            // Spin/sleep so the monotonic clock advances between reads.
            std::thread::sleep(std::time::Duration::from_micros(200));
            let current = shared.current_time_secs();
            assert!(
                current >= previous,
                "display time must be non-decreasing: {current} < {previous}"
            );
            assert!(
                (lower..=upper).contains(&current),
                "display time {current} should stay within [{lower}, {upper}]"
            );
            if current > lower && current < upper {
                advanced_strictly_between = true;
            }
            previous = current;
        }
        assert!(
            advanced_strictly_between,
            "interpolation branch must produce a value strictly inside ({lower}, {upper}); \
             otherwise the test does not exercise the render clock"
        );
    }

    #[test]
    fn non_seek_current_time_uses_authoritative_position_frames() {
        let shared = SharedState::new();
        shared.sample_rate.store(1_000, Ordering::Relaxed);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(110, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);
        shared.load_generation.store(9, Ordering::Release);
        shared.mark_render_clock_span(100, 110);

        std::thread::sleep(std::time::Duration::from_millis(3));

        assert_eq!(shared.current_time_secs(), 0.110);
    }

    #[test]
    fn render_clock_accepts_zero_as_a_valid_monotonic_anchor() {
        let shared = SharedState::new();
        shared.sample_rate.store(1_000, Ordering::Relaxed);
        shared
            .playback_clock
            .callback
            .position_frames
            .store(100, Ordering::Relaxed);
        shared.state.store(PlayerState::Playing);
        shared.load_generation.store(9, Ordering::Release);
        shared.mark_seek_generation_applied(9);
        shared.publish_render_clock(100, 110, 0, true);

        assert_eq!(shared.render_clock_snapshot(), Some((100, 110, 0, 1.0)));
        assert!((0.100..=0.110).contains(&shared.current_time_secs()));
    }

    #[test]
    fn render_clock_reset_has_explicit_invalid_state() {
        let shared = SharedState::new();
        shared.publish_render_clock(100, 110, 0, true);
        assert!(shared.render_clock_snapshot().is_some());

        shared.reset_render_clock(105);

        assert_eq!(shared.render_clock_snapshot(), None);
        assert_eq!(
            shared
                .playback_clock
                .render
                .render_clock_start_frame
                .load(Ordering::Relaxed),
            105
        );
        assert_eq!(
            shared
                .playback_clock
                .render
                .render_clock_end_frame
                .load(Ordering::Relaxed),
            105
        );
    }

    #[test]
    fn playback_clock_write_domains_are_cache_line_isolated() {
        assert_eq!(std::mem::align_of::<RequestedClock>(), 64);
        assert_eq!(std::mem::align_of::<CallbackClock>(), 64);
        assert_eq!(std::mem::align_of::<RenderClock>(), 64);

        let clock = PlaybackClock::new();
        let base = &clock as *const PlaybackClock as usize;
        let requested = &clock.requested as *const RequestedClock as usize - base;
        let callback = &clock.callback as *const CallbackClock as usize - base;
        let render = &clock.render as *const RenderClock as usize - base;

        assert_eq!(requested % 64, 0);
        assert_eq!(callback % 64, 0);
        assert_eq!(render % 64, 0);
        assert!(callback >= requested + 64);
        assert!(render >= callback + 64);
    }

    #[test]
    fn active_output_stream_key_tracks_runtime_format_and_mode() {
        let shared = SharedState::new();
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.device_id.store(3, Ordering::Relaxed);
        shared.exclusive_mode.store(false, Ordering::Relaxed);
        shared
            .prefer_default_output_config
            .store(false, Ordering::Relaxed);

        shared.mark_active_output_stream(44_100, 44_100, 2, 2);
        assert!(shared.active_output_stream_matches_current());

        shared.sample_rate.store(48_000, Ordering::Relaxed);
        assert!(!shared.active_output_stream_matches_current());

        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared
            .prefer_default_output_config
            .store(true, Ordering::Relaxed);
        assert!(!shared.active_output_stream_matches_current());

        shared
            .prefer_default_output_config
            .store(false, Ordering::Relaxed);
        shared.exclusive_mode.store(true, Ordering::Relaxed);
        assert!(!shared.active_output_stream_matches_current());

        shared.clear_active_output_stream();
        assert_eq!(
            shared
                .active_stream_source_sample_rate
                .load(Ordering::Acquire),
            0
        );
    }

    #[test]
    fn active_output_stream_matches_source_identity_after_channel_fallback() {
        let shared = SharedState::new();
        shared.sample_rate.store(48_000, Ordering::Relaxed);
        shared.channels.store(6, Ordering::Relaxed);
        shared.mark_active_output_stream(48_000, 48_000, 6, 2);

        assert!(shared.active_output_stream_matches_current());
        assert_eq!(
            shared.active_stream_source_channels.load(Ordering::Relaxed),
            6
        );
        assert_eq!(shared.active_stream_channels.load(Ordering::Relaxed), 2);

        shared.channels.store(8, Ordering::Relaxed);
        assert!(!shared.active_output_stream_matches_current());
    }

    #[test]
    fn accepted_shared_fallback_matches_its_request_without_hiding_actual_mode() {
        use super::super::settings_runtime::OutputSettingsRequest;
        let shared = SharedState::new();
        shared.sample_rate.store(44_100, Ordering::Relaxed);
        shared.channels.store(1, Ordering::Relaxed);
        shared.device_id.store(3, Ordering::Relaxed);
        shared.exclusive_mode.store(true, Ordering::Relaxed);
        shared.mark_active_output_stream_with_settings(
            44_100,
            48_000,
            1,
            2,
            OutputSettingsRequest::default(),
        );
        assert!(!shared.active_output_stream_matches_current());
        shared.accept_active_output_request(OutputSettingsRequest {
            revision: 4,
            device_id: Some(3),
            exclusive_mode: true,
        });
        assert!(shared.active_output_stream_matches_current());
        assert!(!shared.active_stream_exclusive_mode.load(Ordering::Acquire));
        assert_eq!(shared.active_stream_device_id.load(Ordering::Acquire), -1);
        shared.device_id.store(4, Ordering::Relaxed);
        assert!(!shared.active_output_stream_matches_current());
        shared.device_id.store(3, Ordering::Relaxed);
        shared.exclusive_mode.store(false, Ordering::Relaxed);
        assert!(!shared.active_output_stream_matches_current());
        shared.exclusive_mode.store(true, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        assert!(!shared.active_output_stream_matches_current());
        shared.clear_active_output_stream();
        assert!(!shared.active_output_stream_matches_current());
    }
}

/// Audio device info
#[derive(Debug, Clone, Serialize)]
pub struct AudioDeviceInfo {
    pub id: usize,
    pub name: String,
    pub is_default: bool,
    pub sample_rate: Option<u32>,
}
