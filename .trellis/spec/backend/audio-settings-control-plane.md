# Audio Settings Control Plane

## 1. Scope / Trigger

Apply this contract whenever a persistent engine setting, a realtime audio
preview, startup hydration, or an engine-visible settings readback changes.

The purpose is to prevent the same setting from being independently owned by
`settings.json`, `AudioPlayer`, DSP atomics, SQLite projections, application
services and native form state.

## 2. Signatures

The backend authority is `AudioSettingsCoordinator`:

```rust
pub fn snapshot(&self) -> AudioSettingsSnapshot;

pub fn commit(
    &self,
    player: &Mutex<AudioPlayer>,
    update: EngineSettingsUpdate,
    base_revision: Option<u64>,
    preview_session_id: Option<&str>,
) -> Result<AudioSettingsSnapshot, AudioSettingsCommitError>;

pub fn preview_volume(
    &self,
    player: &mut AudioPlayer,
    session_id: &str,
    seq: u64,
    volume: f32,
) -> Result<(bool, AudioSettingsSnapshot), String>;

pub fn preview_equalizer(
    &self,
    player: &mut AudioPlayer,
    session_id: &str,
    seq: u64,
    bands: [f64; 10],
    preamp_db: f64,
) -> Result<(bool, AudioSettingsSnapshot), String>;

pub fn cancel_preview(
    &self,
    player: &mut AudioPlayer,
    session_id: &str,
) -> Result<AudioSettingsSnapshot, String>;
```

Native controls submit typed commands through `application::settings`.
`PreviewPatch` carries one complete command, including the full equalizer curve.

Band order is `config::EQ_BAND_KEYS`. The old optional-field/map preview payload
is removed; a preview cannot borrow a missing preamp or silently flatten omitted
bands.

A snapshot has two independent versions:

```json
{
  "revision": 12,
  "state_revision": 47,
  "desired": {},
  "effective": {},
  "apply_status": {},
  "has_active_preview": false
}
```

`revision` changes only after a durable commit. `state_revision` changes after
every observable coordinator mutation, including accepted preview, cancel,
expiry, and commit.

## 3. Contracts

### Model, input and persistence ownership

- `config::EngineSettings` is the complete audio model. It owns pure normalization
  and patch application; `config::rules` defines shared bounds and accepted values.
  Loading normalizes values, while user patches and previews reject invalid values.
- `environment` creates startup inputs from one immutable process snapshot.
  `settings::load_or_create` names its missing-file write explicitly;
  `settings::save` and `SettingsManager` own JSON persistence and recovery.
  Generic same-directory file publication belongs to `atomic_file`.
- Snapshots use `EngineSettings` directly for both desired and effective values;
  there is no flattened shadow model. These remain separate revisions because
  decoder/output/EQ receipts can lag committed intent.
- The local `setting_fields!` declaration owns patch names/types, model locations,
  copy operations and application boundaries. Adding a field must also satisfy
  the player's exhaustive actuator match and explicit validation rules.
  Startup and live changes use that same dispatch. Only non-editable tuning
  parameters have startup-only initialization; there is no second hydration pass.
  `fade_enabled`, `fade_duration_ms`, `transition_mode` and
  `crossfade_duration_ms` use this live patch path. The player publishes fade
  settings and crossfade duration through callback-visible atomics, and gates
  crossfade admission on the transition mode and next-track preload preference.
- `remember_device_volume`, `pause_on_device_switch` and the bounded
  `device_volumes` map are also owned by `EngineSettings` and this coordinator.
  Volume commits update the uniquely identified active output's entry; a
  user-selected output switch commits the outgoing volume and restores the
  destination entry in the same patch. While following the system default on
  `default_output_monitor` owns Windows `IMMNotificationClient` render-console
  notifications, endpoint re-enumeration, and the one-second polling fallback
  used elsewhere or when its native watcher is unavailable. It publishes
  normalized old/new endpoint identities; the engine event bridge submits the
  resulting transition through the control lane. A pinned output ignores
  default changes. Endpoint keys are stable platform IDs when available,
  otherwise host plus a unique device name; ambiguous devices are not remembered.
  The map is limited to 30 entries and 1024 UTF-8 bytes per key. Both policies
  default off. Device-volume bookkeeping and pause intent are derived by the
  single pure device-output transition policy shared by explicit selection and
  followed-default changes. Both paths use `pause_for_output_switch`; explicit
  selection retains its ordered settings/output request, while a system-default
  change submits an explicit audio-thread reinitialization. The audio-thread
  owner alone applies that pause policy to watchdog recovery. A successful
  rebuild stays paused until the user resumes; with the policy off, output
  recovery preserves active playback.
- `AudioPlayer.config` is the player's configuration cache. Removed device,
  exclusive, dither and loudness mirror fields have no compatibility accessors.
  Output requests/receipts and DSP atomics retain their distinct delivery roles.
  Dynamic-loudness `ref_volume_db` configures the compensation onset threshold;
  listening volume comes from the volume control, not that tuning field.
- PCM window preferences use the fixed domain ceiling. Reading or saving settings
  does not consult `DECODE_MAX_MEMORY_MB`; the player's decoded-memory ledger owns
  actual allocation admission. Editing another setting cannot silently rewrite
  the PCM preference from process environment.
- Unknown EQ type strings are rejected on JSON input. Environment input explicitly
  chooses its default. There is no catch-all legacy IIR deserialization path.

### Single writer

- `AudioSettingsCoordinator` is the only persistent audio-settings writer.
- Application commands submit typed patches. They must not save settings and
  then independently mutate `AudioPlayer`, DSP atomics, or active SQLite records.
- `AudioSettingsCoordinator::commit` owns persistent DSP writes, including EQ,
  crossfeed, dynamic loudness, dither/noise shaping, output bits, and saturation
  enabled/drive/mix. Callers submit `EngineSettingsUpdate` directly.
- The API-only `device_configs` and `dsp_configs` archives and `EffectService`
  are removed. Output enumeration belongs to `PlaybackService::devices`.
  Transient effect edits and external room-IR loading exposed only by the retired
  HTTP host are removed with their command/state paths. FIR EQ remains supported
  through the settings coordinator and its ordered publication receipts.

### Persistence ordering

The required commit order is:

1. validate the patch and its base revision;
2. merge it into the latest desired settings;
3. write a same-directory temporary file, flush it, and atomically replace
   `settings.json`;
4. publish desired state and advance `revision`;
5. apply typed runtime actuators;
6. publish verified effective values and apply status;
7. advance `state_revision` and return the snapshot.

A persistence failure leaves both the previous file and in-memory committed
settings unchanged. A runtime failure after persistence leaves desired state
committed, keeps the last verified effective value, and reports `failed`.

### Desired, effective, and apply class

| Class | Examples | Snapshot behavior |
|---|---|---|
| Live | volume, EQ, dither, loudness, saturation, crossfeed, playback fade | update `effective` after actuator success |
| Next track | target sample rate, resample/cache/streaming/prefetch policy | update `desired`; keep prior `effective`; report `next_track` |
| Output rebuild | device and exclusive mode | update `desired`; keep prior `effective`; report `restart_output` |
| Failed | any applicator error | keep last verified `effective`; report a safe message |

Atomics and `AudioPlayer.config` are actuator caches, not persistence owners.
Decoder completion and streaming readiness carry the committed revision captured
when the load began. Output startup captures one `OutputSettingsRequest`
(revision, device, exclusive mode), and acknowledges only after native startup
succeeds. Device/default or exclusive/shared fallback reports failure for the
requested output settings, retaining the prior verified effective values.
The callback admission key binds an accepted fallback to the request that opened
it, separately from actual device/mode readback. It must allow that fallback to
render while still rejecting a later source/device/mode change; comparing the
actual shared mode against an exclusive request would silence the fallback.

`reconcile_runtime(&AudioPlayer)` applies receipts only to deferred fields of the
matching class with `status.revision <= receipt.revision`. A later load consumes
earlier unchanged fields too; fields changed after that load began stay pending.
Applied fields are not overwritten by late receipts. Reconciliation advances
`state_revision` without a durable commit. Pending decoder/output changes cancel preloads and prevent stale
gapless promotion until a fresh load/output consumes the requested settings.

### Patch and conflict rules

- Missing field means unchanged.
- JSON `null` explicitly clears nullable `device_id` and
  `target_samplerate`.
- A concrete value sets the field.
- A stale patch may rebase when none of its fields changed after
  `base_revision`.
- A stale overlapping patch returns a typed conflict with the changed fields
  and current snapshot.
- Omitting the base revision selects last-writer-wins semantics; callers that
  need conflict detection supply the revision from their settings snapshot.

### Preview lifecycle

- Preview never writes `settings.json` or advances committed `revision`.
- Each setting domain has one active native gesture. A newer gesture replaces
  the previous overlay in that domain; independent volume and EQ gestures do
  not replace each other. Replaced, cancelled and expired sessions are closed.
- Each gesture has a monotonically increasing `seq`; `seq <= latest` is
  ignored, including delayed updates from the replaced gesture.
- Accepted preview, cancel, and expiry advance `state_revision`.
- Cancel and expiry restore the latest committed desired value. They do not
  reveal an older gesture overlay.
- `PreviewPatch::Equalizer { bands: [f64; 10], preamp_db: f64 }` supplies a complete
  curve. Commit supplies explicit final values;
  removing an overlay does not implicitly merge it into the patch.
- Closed and expired sessions receive a bounded tombstone so delayed work cannot
  resurrect an old preview. The snapshot publishes only `has_active_preview`;
  consumers do not depend on a cross-session preview ordering payload.
- Committing a session removes its overlay without an audible intermediate
  rollback.
- Observable mutations publish complete snapshots through the coordinator's
  watch channel, including expiry during an error return. Subscribers may
  observe coalesced intermediate snapshots.

### Equalizer control and callback boundary

- `eq_enabled` and `eq_preamp_db` are persisted alongside `eq_type`/`eq_bands`.
  Fresh settings start disabled at 0 dB. Persisted documents require the current
  fields; missing keys do not receive compatibility defaults. EQ band names use
  `EQ_BAND_KEYS` only; former aliases such as `1k` are not accepted.
  Bands accept finite ±15 dB,
  preamp finite ±12 dB. Disabling keeps the selected mode and curve, removes only
  the FIR EQ component before authorizing IIR processing.
- One `AtomicIirEqParams::write` publishes the complete gains/enabled snapshot.
  `EqPreampProcessor` follows Volume in the source-rate chain, with a 1024-source-
  frame linear ramp shared by every channel. Its gain word also carries an active
  bit; FIR/off bypass at unity. FIR instead multiplies the preamp into its IR,
  after Saturation in the chain, so nonlinear processing makes the modes unequal.
- FIR previews retain only the newest target for the 100 ms interval. Final commit,
  cancel and expiry discard delayed values and apply the final winner. Repeated
  identical runtime configurations do not rebuild the FIR kernel.
- `ApplyEqualizer { request_id, ir_data, channels, gains, iir_enabled, preamp_gain }`
  binds a result to the latest request. Each chain first acknowledges a local
  preamp/IIR hold; only then may control publish its prepared FIR kernel. When
  leaving FIR, the local gate waits for that convolver's adopted replacement
  generation or drained disabled generation before enabling IIR/preamp again.
  An in-flight block must never process both preamp locations.
- A successfully registered new IIR chain may receive a one-time exact-epoch
  initial grant before installation: it has no previous FIR block and must not
  render a spurious unity-preamp block. Superseded epochs and subsequent mode
  changes still require hold. Consuming the grant must not implicitly reset or
  revive a finished processor. Finish-only calls cannot manufacture hold or an
  application receipt; pending work waits for later input/reset or chain removal.
- Live FIR acknowledgement follows a successful nonempty convolver process after
  that chain's gate reaches its target. A parked chain retains its own handoff and
  does not block an active chain. The 10 ms control poll is bounded to a short
  transition window, then normal idle maintenance resumes.
- With no live chain, an EQ receipt confirms a prepared plan for later registration.
  IIR-only edits confirm control snapshot publication. Neither proves delivery to
  a device or audible output. Pending/failed FIR requests preserve the last
  verified effective configuration; late request IDs cannot overwrite it.
- All kernel construction, publication, reclamation and receipt locks are on the
  control thread. Callback gates use bounded atomic loads/stores and no allocation.

### Lock boundary

Settings mutations are admitted to the existing ordered control lane. The coordinator serializes commit and preview operations there; do not add a second persistence actor or independently reordered queue. A commit validates the patch and revision, releases the coordinator-state and player locks for the synchronous repository write, then reacquires them to publish the committed desired revision and apply runtime actuators. Thus slow file I/O does not hold either mutex, while command order and persistence-before-publication remain intact. The coordinator-state mutex remains held across the runtime/preview transition so desired/effective/status and overlay semantics stay serialized. FIR construction and publication remain off the realtime callback; the callback consumes only lock-free published parameters and bounded handoff state.

## 4. Validation & Error Matrix

| Condition | Required result |
|---|---|
| Empty patch | Reject; no revision change |
| Non-finite/out-of-range numeric value | Reject; no persistence or runtime mutation |
| Unknown enum or EQ band | Reject with field context |
| Base revision newer than current state | Reject |
| Stale, non-overlapping patch | merge onto latest desired state |
| Stale, overlapping patch | Typed conflict with current snapshot |
| Temporary write/replace failure | Old file and in-memory desired state remain |
| Runtime actuator failure after persistence | Committed snapshot with `failed` status and desired/effective divergence |
| Receipt predates a field's current revision | Keep that field pending and preserve its verified effective value |
| Matching output receipt fails, then succeeds on retry | `failed` with divergence, then `applied` with effective value updated |
| Preview sequence is stale | `accepted=false` and current snapshot |
| Preview arrives after cancel/expiry | `accepted=false`; do not recreate the overlay |
| Preview session id is empty or over 128 bytes | Reject |
| EQ is disabled while bands or preamp change | Persist/preview the values without re-enabling EQ |
| FIR target is queued or awaits a paused callback | `pending`; retain verified effective values |
| FIR build/application fails | `failed`; desired remains committed, effective unchanged |
| FIR switches to IIR | Retire the FIR kernel before allowing the IIR preamp |

## 5. Good / Base / Bad Cases

- Good: PlayerBar previews 35%, commits once, then an unrelated resampling
  patch commits; desired and effective volume remain 35%.
- Base: a volume gesture becomes one coordinator volume commit.
- Bad: a settings caller reads a full stale `EngineSettings`, changes one
  field, saves it, and reapplies every field to `AudioPlayer`.
- Bad: cancel removes the overlay but expiry has no tombstone, allowing a late
  preview request to restore the expired value.
- Bad: callers order preview snapshots only by committed `revision`;
  preview/cancel snapshots can share that revision and still have different
  effective state.

## 6. Tests Required

- Same-field stale conflict and unrelated-field stale rebase.
- Missing versus explicit `null` versus concrete nullable patch values.
- PlayerBar volume commit followed by unrelated settings commit.
- Preview sequence ordering, replacement by a newer gesture, cancellation,
  expiry, and delayed requests after each closure.
- Monotonic `state_revision` across preview/cancel/expiry/commit.
- Preview accepts a complete curve with explicit preamp; incomplete curves are
  rejected before reaching the coordinator.
- Persistence failure leaves in-memory committed state and the previous durable
  file unchanged.
- Startup hydration reaches lock-free volume, EQ/FIR mode, dither/noise
  shaping, output bits, and next-track configuration caches.
- Current JSON round trips and rejection of missing fields/old aliases, disabled/mode combinations, full preview sequence order,
  one active gesture per domain, TTL/tombstones, FIR coalescing and explicit final commit.
- Preamp ±12 dB independent numerical reference, 1024-frame ramps, multichannel
  phase agreement, reset and zero-allocation in-place/out-of-place processing.
- Deterministic commands between the real preamp and convolver stages: no double
  gain, adoption/drain gating, parked resume, superseded
  publication, no-live registration and finish/reset. `eq_handoff` tests run the
  production wrappers inside the allocation guard.
- Decoder and output receipts, older-revision rejection, failure/retry, and
  monotonic subscription snapshots for preview/cancel/expiry/commit.
- Device volume memory saves the outgoing endpoint and restores the incoming
  default only while following the system default; a pinned endpoint ignores
  default changes. Startup restores a remembered current-default volume.
- Default endpoint changes submit output reinitialization to the audio-thread
  owner; explicit selection keeps its settings request boundary. Both use the
  shared pause decision. Watchdog recovery applies the same policy in its owner
  thread and never resumes playback automatically.
- `scripts/cargo.ps1 fmt --all -- --check`, application tests, and the desktop
  integration target after modifying this boundary.

## 7. Wrong vs Correct

### Wrong

```rust
let mut settings = manager.lock().get_settings();
settings.preemptive_resample = false;
manager.lock().save()?;
apply_settings_to_player(player, &settings); // replays stale volume and EQ
```

### Correct

```rust
let snapshot = data.audio_settings.commit(
    &data.player,
    EngineSettingsUpdate {
        preemptive_resample: Some(false),
        ..EngineSettingsUpdate::default()
    },
    Some(base_revision),
    None,
)?;
```

Only the dirty field participates in conflict detection, persistence, runtime
application, and status reporting.

The DSP context keeps the FIR seed, live-chain registrations, epoch and pending
receipt in one `EqPublication` under one control-side mutex. FIR enabled state is
derived from the seed, not mirrored in another atomic. Each callback gate derives
IIR admission from completion of FIR drain; it does not publish an independent
allow-IIR flag. Callbacks never acquire the publication mutex.

For EQ mode changes, publishing a kernel immediately after `set_active(false)`
can still catch an old callback after its preamp stage (bad). Publish through
`begin_eq_transition` and drive `maintain_eq_transition` on the control loop;
its per-chain hold establishes the necessary stage boundary (correct).
