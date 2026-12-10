//! Versioned, single-writer control plane for persistent audio settings.
//!
//! The coordinator owns committed intent (`desired`), verified/applied runtime
//! state (`effective`), per-field revisions, and temporary preview overlays.
//! Application services submit commands here instead of independently mutating
//! the settings file and `AudioPlayer`.

mod device_volume;

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, MutexGuard};
use serde::Serialize;

use crate::config::{EngineSettings, EngineSettingsUpdate, EqType, SettingField};
use crate::player::AudioPlayer;
use crate::settings::SharedSettingsManager;
pub(crate) use device_volume::DefaultOutputChangePlan;
use device_volume::{plan_default_output_change, prepare_output_update};

const DEFAULT_PREVIEW_TTL: Duration = Duration::from_secs(10);
const CLOSED_PREVIEW_TTL: Duration = Duration::from_secs(60);
const MAX_PREVIEW_SESSION_ID_LEN: usize = 128;

const FIR_PREVIEW_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSettingsApplyState {
    Applied,
    Pending,
    NextTrack,
    RestartOutput,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioSettingApplyStatus {
    pub state: AudioSettingsApplyState,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioSettingsSnapshot {
    pub revision: u64,
    /// Monotonic version for every observable control-plane mutation,
    /// including preview/cancel/expiry changes that do not commit settings.
    pub state_revision: u64,
    pub desired: EngineSettings,
    pub effective: EngineSettings,
    pub apply_status: BTreeMap<String, AudioSettingApplyStatus>,
    pub has_active_preview: bool,
}

#[derive(Debug)]
pub enum AudioSettingsCommitError {
    Invalid(String),
    Conflict {
        fields: Vec<String>,
        snapshot: Box<AudioSettingsSnapshot>,
    },
    Persistence(String),
}

impl std::fmt::Display for AudioSettingsCommitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::Persistence(message) => formatter.write_str(message),
            Self::Conflict { fields, .. } => {
                write!(formatter, "Audio settings conflict: {}", fields.join(", "))
            }
        }
    }
}

impl std::error::Error for AudioSettingsCommitError {}

#[derive(Debug, Clone)]
struct VolumePreview {
    session_id: String,
    seq: u64,
    volume: f32,
    updated_at: Instant,
}

#[derive(Debug, Clone)]
struct EqPreview {
    session_id: String,
    seq: u64,
    bands: HashMap<String, f64>,
    preamp_db: f64,
    updated_at: Instant,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum PreviewDomain {
    Volume,
    Equalizer,
}

struct CoordinatorState {
    revision: u64,
    state_revision: u64,
    desired: EngineSettings,
    effective: EngineSettings,
    field_revisions: HashMap<SettingField, u64>,
    apply_status: BTreeMap<SettingField, AudioSettingApplyStatus>,
    // The native client has one gesture lane per control. A newer gesture
    // replaces the old one; there is no stack of competing client overlays.
    volume_preview: Option<VolumePreview>,
    eq_preview: Option<EqPreview>,
    closed_previews: HashMap<(PreviewDomain, String), Instant>,
    pending_eq: Option<EngineSettings>,
    eq_in_flight: Option<(u64, EngineSettings)>,
    last_fir_apply: Option<Instant>,
}

impl CoordinatorState {
    fn new(settings: EngineSettings) -> Self {
        let field_revisions = SettingField::ALL
            .into_iter()
            .map(|field| (field, 0))
            .collect();
        let mut apply_status: BTreeMap<SettingField, AudioSettingApplyStatus> = SettingField::ALL
            .into_iter()
            .map(|field| {
                (
                    field,
                    AudioSettingApplyStatus {
                        state: AudioSettingsApplyState::Applied,
                        revision: 0,
                        message: None,
                    },
                )
            })
            .collect();
        let mut effective = settings.clone();
        if settings.eq_enabled && settings.eq_type == EqType::Fir {
            effective.eq_enabled = false;
            for field in SettingField::ALL.into_iter().filter(|field| field.is_eq()) {
                apply_status
                    .get_mut(&field)
                    .expect("every setting field has an apply status")
                    .state = AudioSettingsApplyState::Pending;
            }
        }
        Self {
            revision: 0,
            state_revision: 0,
            desired: settings.clone(),
            effective,
            field_revisions,
            apply_status,
            volume_preview: None,
            eq_preview: None,
            closed_previews: HashMap::new(),
            pending_eq: None,
            eq_in_flight: None,
            last_fir_apply: None,
        }
    }

    fn snapshot(&self) -> AudioSettingsSnapshot {
        AudioSettingsSnapshot {
            revision: self.revision,
            state_revision: self.state_revision,
            desired: self.desired.clone(),
            effective: self.effective.clone(),
            apply_status: self
                .apply_status
                .iter()
                .map(|(field, status)| (field.as_str().to_string(), status.clone()))
                .collect(),
            has_active_preview: self.volume_preview.is_some() || self.eq_preview.is_some(),
        }
    }
}

pub struct AudioSettingsCoordinator {
    repository: SharedSettingsManager,
    state: Mutex<CoordinatorState>,
    preview_ttl: Duration,
    changes: tokio::sync::watch::Sender<AudioSettingsSnapshot>,
}

// Publish after all mutations (including expiry on an error return), while the
// state lock still serializes competing writers. Receivers may coalesce updates.
struct StateMutation<'a> {
    state: MutexGuard<'a, CoordinatorState>,
    changes: &'a tokio::sync::watch::Sender<AudioSettingsSnapshot>,
    previous_revision: u64,
}

impl std::ops::Deref for StateMutation<'_> {
    type Target = CoordinatorState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl std::ops::DerefMut for StateMutation<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}

impl Drop for StateMutation<'_> {
    fn drop(&mut self) {
        if self.state.state_revision != self.previous_revision {
            self.changes.send_replace(self.state.snapshot());
        }
    }
}

impl AudioSettingsCoordinator {
    pub(crate) fn persisted(&self) -> EngineSettings {
        self.repository.lock().get_settings()
    }

    pub fn new(repository: SharedSettingsManager) -> Self {
        Self::with_preview_ttl(repository, DEFAULT_PREVIEW_TTL)
    }

    fn with_preview_ttl(repository: SharedSettingsManager, preview_ttl: Duration) -> Self {
        let desired = repository.lock().get_settings();
        let state = CoordinatorState::new(desired);
        let (changes, _) = tokio::sync::watch::channel(state.snapshot());
        Self {
            repository,
            state: Mutex::new(state),
            preview_ttl,
            changes,
        }
    }

    pub fn snapshot(&self) -> AudioSettingsSnapshot {
        self.state.lock().snapshot()
    }

    /// Build the durable volume/map patch for a system-default endpoint change.
    /// `None` means the user pinned an output, device memory is disabled, or
    /// the endpoint identity did not change. Output rebuilding is coordinated
    /// separately by the audio-thread owner.
    pub(crate) fn plan_default_output_change(
        &self,
        old_key: Option<&str>,
        new_key: Option<&str>,
    ) -> Option<DefaultOutputChangePlan> {
        let current = self.state.lock().desired.clone();
        plan_default_output_change(&current, old_key, new_key)
    }

    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<AudioSettingsSnapshot> {
        self.changes.subscribe()
    }

    fn mutation(&self) -> StateMutation<'_> {
        let state = self.state.lock();
        let previous_revision = state.state_revision;
        StateMutation {
            state,
            changes: &self.changes,
            previous_revision,
        }
    }

    pub(crate) fn reconcile_runtime(&self, player: &AudioPlayer) -> bool {
        use std::sync::atomic::Ordering;
        let shared = player.shared_state();
        let revision = shared
            .settings_runtime
            .next_track_applied
            .load(Ordering::Acquire);
        let mut state = self.mutation();
        if state.eq_in_flight.is_none()
            && state.pending_eq.is_none()
            && state.apply_status[&SettingField::EqBands].state == AudioSettingsApplyState::Pending
        {
            state.eq_in_flight = Some((player.eq_request_id(), state.desired.clone()));
        }
        let mut changed = acknowledge_deferred_fields(
            &mut state,
            revision,
            AudioSettingsApplyState::NextTrack,
            Ok(()),
        );
        if let Some(ack) = shared.settings_runtime.take_output_acknowledgement() {
            changed |= acknowledge_deferred_fields(
                &mut state,
                ack.revision,
                AudioSettingsApplyState::RestartOutput,
                ack.result,
            );
        }
        changed |= acknowledge_eq(&mut state, player);
        if changed {
            state.state_revision = state.state_revision.saturating_add(1);
        }
        changed
    }

    /// Called on the ordered control lane, which serializes persistence and
    /// runtime publication with previews and other settings commands.
    pub(crate) fn commit(
        &self,
        player: &Mutex<AudioPlayer>,
        mut update: EngineSettingsUpdate,
        base_revision: Option<u64>,
        preview_session_id: Option<&str>,
    ) -> Result<AudioSettingsSnapshot, AudioSettingsCommitError> {
        if let Some(session_id) = preview_session_id {
            validate_preview_session_id(session_id).map_err(AudioSettingsCommitError::Invalid)?;
        }
        if let Some(eq_type) = update.eq_type.as_mut() {
            *eq_type = eq_type.to_ascii_uppercase();
        }
        crate::config::rules::validate_update(&update)
            .map_err(AudioSettingsCommitError::Invalid)?;
        let explicit_fields = update.changed_fields();
        if explicit_fields.is_empty() {
            return Err(AudioSettingsCommitError::Invalid(
                "Audio settings patch must contain at least one field".to_string(),
            ));
        }

        // Check the committed revision before touching disk. No other settings
        // writer can interleave on the control lane; readers can still obtain
        // the last published state while persistence is in progress.
        if let Some(base_revision) = base_revision {
            let state = self.state.lock();
            let current_revision = state.revision;
            let conflicts: Vec<String> = explicit_fields
                .iter()
                .filter(|field| {
                    state.field_revisions.get(*field).copied().unwrap_or(0) > base_revision
                })
                .map(|field| field.as_str().to_string())
                .collect();
            drop(state);
            if base_revision > current_revision || !conflicts.is_empty() {
                let mut player = player.lock();
                let mut state = self.mutation();
                expire_previews_locked(&mut state, &mut player, self.preview_ttl);
                return if base_revision > current_revision {
                    Err(AudioSettingsCommitError::Invalid(format!(
                        "Base revision {base_revision} is newer than current revision {current_revision}"
                    )))
                } else {
                    Err(AudioSettingsCommitError::Conflict {
                        fields: conflicts,
                        snapshot: Box::new(state.snapshot()),
                    })
                };
            }
        }

        let current = self.state.lock().desired.clone();
        let needs_device_enumeration = update.device_id.is_some()
            || (current.remember_device_volume && update.volume.is_some())
            || (update.remember_device_volume == Some(true) && !current.remember_device_volume);
        let devices = if needs_device_enumeration {
            AudioPlayer::list_devices()
        } else {
            Vec::new()
        };
        let output_transition = prepare_output_update(&current, &mut update, &devices);
        crate::config::rules::validate_update(&update)
            .map_err(AudioSettingsCommitError::Invalid)?;
        let changed_fields = update.changed_fields();
        let eq_configuration_changed = changed_fields.iter().any(|field| field.is_eq());

        // Disk IO is serialized by the control lane but must not hold either
        // the player or coordinator state lock.
        let saved = self.repository.lock().update(update.clone());
        let mut player_guard = player.lock();
        let player = &mut *player_guard;
        let mut state = self.mutation();
        let desired = match saved {
            Ok(desired) => desired,
            Err(error) => {
                expire_previews_locked(&mut state, player, self.preview_ttl);
                return Err(AudioSettingsCommitError::Persistence(error));
            }
        };
        let expired = expire_previews_locked_inner(&mut state, player, self.preview_ttl, false);

        state.revision = state.revision.saturating_add(1);
        let revision = state.revision;
        state.desired = desired.clone();
        for field in &changed_fields {
            state.field_revisions.insert(*field, revision);
        }
        let removed_eq_preview = preview_session_id.is_some_and(|session_id| {
            state
                .eq_preview
                .as_ref()
                .is_some_and(|preview| preview.session_id == session_id)
        });
        if removed_eq_preview {
            close_preview(
                &mut state,
                PreviewDomain::Equalizer,
                preview_session_id.unwrap(),
            );
            state.eq_preview = None;
        }
        if let Some(session_id) = preview_session_id {
            if state
                .volume_preview
                .as_ref()
                .is_some_and(|preview| preview.session_id == session_id)
            {
                close_preview(&mut state, PreviewDomain::Volume, session_id);
                state.volume_preview = None;
            }
            close_preview(&mut state, PreviewDomain::Equalizer, session_id);
            close_preview(&mut state, PreviewDomain::Volume, session_id);
        }

        // Apply the complete EQ winner exactly once below, after closing the committing overlay.
        let apply_result = player
            .pause_for_output_switch(output_transition.pause_before_switch)
            .and_then(|()| {
                player.apply_settings_fields(
                    changed_fields
                        .iter()
                        .copied()
                        .filter(|field| !field.is_eq()),
                    &desired,
                )
            });
        match apply_result {
            Ok(()) => {
                player.publish_settings_revision(
                    revision,
                    changed_fields.iter().any(|field| {
                        apply_state_for_field(*field) == AudioSettingsApplyState::NextTrack
                    }),
                    changed_fields.iter().any(|field| {
                        apply_state_for_field(*field) == AudioSettingsApplyState::RestartOutput
                    }),
                );
                for field in changed_fields {
                    if field.is_eq() {
                        continue;
                    }
                    let apply_state = apply_state_for_field(field);
                    if apply_state == AudioSettingsApplyState::Applied {
                        apply_effective_field(&mut state.effective, &desired, field);
                    }
                    state.apply_status.insert(
                        field,
                        AudioSettingApplyStatus {
                            state: apply_state,
                            revision,
                            message: None,
                        },
                    );
                }
            }
            Err(error) => {
                log::error!(
                    "Audio settings runtime apply failed: revision={}, fields={}, error={}",
                    revision,
                    changed_fields
                        .iter()
                        .map(|field| field.as_str())
                        .collect::<Vec<_>>()
                        .join(","),
                    error
                );
                for field in changed_fields {
                    state.apply_status.insert(
                        field,
                        AudioSettingApplyStatus {
                            state: AudioSettingsApplyState::Failed,
                            revision,
                            message: Some(error.clone()),
                        },
                    );
                }
            }
        }

        reapply_active_volume_preview(&mut state, player);
        if (expired || removed_eq_preview || eq_configuration_changed || state.eq_preview.is_some())
            && let Err(error) = reapply_active_eq_preview(&mut state, player)
        {
            log::error!(
                "Failed to reapply EQ preview after settings commit: revision={}, error={}",
                revision,
                error
            );
        }
        state.state_revision = state.state_revision.saturating_add(1);
        log::info!(
            "Audio settings committed: revision={}, fields={}",
            revision,
            state
                .field_revisions
                .iter()
                .filter_map(|(field, changed_at)| {
                    (*changed_at == revision).then_some(field.as_str())
                })
                .collect::<Vec<_>>()
                .join(",")
        );
        Ok(state.snapshot())
    }

    pub fn preview_volume(
        &self,
        player: &mut AudioPlayer,
        session_id: &str,
        seq: u64,
        volume: f32,
    ) -> Result<(bool, AudioSettingsSnapshot), String> {
        validate_preview_session_id(session_id)?;
        if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err("Volume preview must be between 0.0 and 1.0".to_string());
        }

        let mut state = self.mutation();
        expire_previews_locked(&mut state, player, self.preview_ttl);
        if preview_is_closed(&state, PreviewDomain::Volume, session_id) {
            return Ok((false, state.snapshot()));
        }
        if preview_sequence_is_stale(&state, PreviewDomain::Volume, session_id, seq) {
            return Ok((false, state.snapshot()));
        }

        let now = Instant::now();
        if let Some(replaced) = state.volume_preview.take()
            && replaced.session_id != session_id
        {
            close_preview(&mut state, PreviewDomain::Volume, &replaced.session_id);
        }
        state.volume_preview = Some(VolumePreview {
            session_id: session_id.to_string(),
            seq,
            volume,
            updated_at: now,
        });
        state.effective.volume = volume;
        player.set_volume(volume as f64);
        state.state_revision = state.state_revision.saturating_add(1);
        Ok((true, state.snapshot()))
    }

    pub fn preview_equalizer(
        &self,
        player: &mut AudioPlayer,
        session_id: &str,
        seq: u64,
        bands: [f64; 10],
        preamp_db: f64,
    ) -> Result<(bool, AudioSettingsSnapshot), String> {
        validate_preview_session_id(session_id)?;
        crate::config::rules::validate_numeric_values(
            "EQ band gain",
            bands,
            crate::config::rules::EQ_GAIN_DB,
        )?;
        crate::config::rules::validate_numeric_values(
            "EQ preamp",
            [preamp_db],
            crate::config::rules::EQ_PREAMP_DB,
        )?;
        let mut state = self.mutation();
        expire_previews_locked(&mut state, player, self.preview_ttl);
        if preview_is_closed(&state, PreviewDomain::Equalizer, session_id)
            || preview_sequence_is_stale(&state, PreviewDomain::Equalizer, session_id, seq)
        {
            return Ok((false, state.snapshot()));
        }
        let now = Instant::now();
        if let Some(replaced) = state.eq_preview.take()
            && replaced.session_id != session_id
        {
            close_preview(&mut state, PreviewDomain::Equalizer, &replaced.session_id);
        }
        state.eq_preview = Some(EqPreview {
            session_id: session_id.to_string(),
            seq,
            bands: crate::config::EQ_BAND_KEYS
                .into_iter()
                .zip(bands)
                .map(|(key, gain)| (key.to_string(), gain))
                .collect(),
            preamp_db,
            updated_at: now,
        });
        let target = active_eq_settings(&state);
        let result = apply_eq_target(&mut state, player, target, false);
        state.state_revision = state.state_revision.saturating_add(1);
        result?;
        Ok((true, state.snapshot()))
    }

    pub fn cancel_preview(
        &self,
        player: &mut AudioPlayer,
        session_id: &str,
    ) -> Result<AudioSettingsSnapshot, String> {
        validate_preview_session_id(session_id)?;
        let mut state = self.mutation();
        expire_previews_locked(&mut state, player, self.preview_ttl);
        let removed_volume = state
            .volume_preview
            .as_ref()
            .is_some_and(|preview| preview.session_id == session_id);
        if removed_volume {
            state.volume_preview = None;
        }
        let removed_eq = state
            .eq_preview
            .as_ref()
            .is_some_and(|preview| preview.session_id == session_id);
        if removed_eq {
            state.eq_preview = None;
        }
        let closed_changed = state
            .closed_previews
            .insert(
                (PreviewDomain::Volume, session_id.to_string()),
                Instant::now(),
            )
            .is_none()
            | state
                .closed_previews
                .insert(
                    (PreviewDomain::Equalizer, session_id.to_string()),
                    Instant::now(),
                )
                .is_none();
        if removed_volume {
            reapply_active_volume_preview(&mut state, player);
        }
        if removed_eq && let Err(error) = reapply_active_eq_preview(&mut state, player) {
            state.state_revision = state.state_revision.saturating_add(1);
            return Err(error);
        }
        if removed_volume || removed_eq || closed_changed {
            state.state_revision = state.state_revision.saturating_add(1);
        }
        Ok(state.snapshot())
    }

    pub fn expire_previews(&self, player: &mut AudioPlayer) -> bool {
        let mut state = self.mutation();
        let mut changed = expire_previews_locked(&mut state, player, self.preview_ttl);
        if state.pending_eq.is_some()
            && state
                .last_fir_apply
                .is_none_or(|at| at.elapsed() >= FIR_PREVIEW_INTERVAL)
            && let Some(target) = state.pending_eq.take()
        {
            if let Err(error) = apply_eq_target(&mut state, player, target, true) {
                log::warn!("Apply coalesced EQ preview: {error}");
            }
            state.state_revision = state.state_revision.saturating_add(1);
            changed = true;
        }
        changed
    }
}

fn preview_sequence_is_stale(
    state: &CoordinatorState,
    domain: PreviewDomain,
    session_id: &str,
    seq: u64,
) -> bool {
    match domain {
        PreviewDomain::Volume => state
            .volume_preview
            .as_ref()
            .is_some_and(|preview| preview.session_id == session_id && seq <= preview.seq),
        PreviewDomain::Equalizer => state
            .eq_preview
            .as_ref()
            .is_some_and(|preview| preview.session_id == session_id && seq <= preview.seq),
    }
}

fn preview_is_closed(state: &CoordinatorState, domain: PreviewDomain, session_id: &str) -> bool {
    state
        .closed_previews
        .contains_key(&(domain, session_id.to_string()))
}

fn close_preview(state: &mut CoordinatorState, domain: PreviewDomain, session_id: &str) {
    state
        .closed_previews
        .insert((domain, session_id.to_string()), Instant::now());
}

fn validate_preview_session_id(session_id: &str) -> Result<(), String> {
    if session_id.trim().is_empty() || session_id.len() > MAX_PREVIEW_SESSION_ID_LEN {
        return Err("Preview session id must contain 1 to 128 characters".to_string());
    }
    Ok(())
}

fn apply_state_for_field(field: SettingField) -> AudioSettingsApplyState {
    use crate::config::SettingBoundary;
    match field.boundary() {
        SettingBoundary::Live | SettingBoundary::Eq => AudioSettingsApplyState::Applied,
        SettingBoundary::NextTrack => AudioSettingsApplyState::NextTrack,
        SettingBoundary::Output => AudioSettingsApplyState::RestartOutput,
    }
}

fn apply_effective_field(
    effective: &mut EngineSettings,
    desired: &EngineSettings,
    field: SettingField,
) {
    if field.is_eq() {
        for field in SettingField::ALL.into_iter().filter(|field| field.is_eq()) {
            field.copy_value(desired, effective);
        }
    } else {
        field.copy_value(desired, effective);
    }
}

fn acknowledge_deferred_fields(
    state: &mut CoordinatorState,
    revision: u64,
    class: AudioSettingsApplyState,
    result: Result<(), String>,
) -> bool {
    if revision > state.revision {
        return false;
    }
    let desired = &state.desired;
    let mut changed = false;
    for (field, status) in &mut state.apply_status {
        // A later load also consumes earlier, unchanged fields. Pending fields
        // changed after this load began must keep their last verified value.
        if apply_state_for_field(*field) != class
            || status.revision > revision
            || !matches!(
                status.state,
                AudioSettingsApplyState::NextTrack
                    | AudioSettingsApplyState::RestartOutput
                    | AudioSettingsApplyState::Failed
            )
        {
            continue;
        }
        let next_state = if result.is_ok() {
            AudioSettingsApplyState::Applied
        } else {
            AudioSettingsApplyState::Failed
        };
        let message = result.as_ref().err().cloned();
        changed |= status.state != next_state || status.message != message;
        status.state = next_state;
        status.message = message;
        if result.is_ok() {
            apply_effective_field(&mut state.effective, desired, *field);
        }
    }
    changed
}

fn expire_previews_locked(
    state: &mut CoordinatorState,
    player: &mut AudioPlayer,
    preview_ttl: Duration,
) -> bool {
    expire_previews_locked_inner(state, player, preview_ttl, true)
}

fn expire_previews_locked_inner(
    state: &mut CoordinatorState,
    player: &mut AudioPlayer,
    preview_ttl: Duration,
    restore_eq: bool,
) -> bool {
    let now = Instant::now();
    let expired_volume_session = state
        .volume_preview
        .as_ref()
        .filter(|preview| now.duration_since(preview.updated_at) >= preview_ttl)
        .map(|preview| preview.session_id.clone());
    let expired_eq_session = state
        .eq_preview
        .as_ref()
        .filter(|preview| now.duration_since(preview.updated_at) >= preview_ttl)
        .map(|preview| preview.session_id.clone());
    let volume_changed = expired_volume_session.is_some();
    let eq_changed = expired_eq_session.is_some();
    if volume_changed {
        state.volume_preview = None;
    }
    if eq_changed {
        state.eq_preview = None;
    }
    if let Some(session_id) = &expired_volume_session {
        state
            .closed_previews
            .insert((PreviewDomain::Volume, session_id.clone()), now);
    }
    if let Some(session_id) = &expired_eq_session {
        state
            .closed_previews
            .insert((PreviewDomain::Equalizer, session_id.clone()), now);
    }
    state
        .closed_previews
        .retain(|_, closed_at| now.duration_since(*closed_at) < CLOSED_PREVIEW_TTL);
    if volume_changed {
        reapply_active_volume_preview(state, player);
    }
    if eq_changed
        && restore_eq
        && let Err(error) = reapply_active_eq_preview(state, player)
    {
        log::error!("Failed to restore EQ after preview expiry: {}", error);
    }
    if volume_changed || eq_changed {
        state.state_revision = state.state_revision.saturating_add(1);
    }
    volume_changed || eq_changed
}

fn reapply_active_volume_preview(state: &mut CoordinatorState, player: &mut AudioPlayer) {
    let volume = state
        .volume_preview
        .as_ref()
        .map(|preview| preview.volume)
        .unwrap_or(state.desired.volume);
    state.effective.volume = volume;
    player.set_volume(volume as f64);
}

fn active_eq_settings(state: &CoordinatorState) -> EngineSettings {
    let mut settings = state.desired.clone();
    if let Some(preview) = state.eq_preview.as_ref() {
        settings.eq_bands = Some(preview.bands.clone());
        settings.eq_preamp_db = preview.preamp_db;
    }
    settings
}

fn set_eq_status(
    state: &mut CoordinatorState,
    status: AudioSettingsApplyState,
    message: Option<String>,
) {
    for field in SettingField::ALL.into_iter().filter(|field| field.is_eq()) {
        state.apply_status.insert(
            field,
            AudioSettingApplyStatus {
                state: status,
                revision: state.revision,
                message: message.clone(),
            },
        );
    }
}

fn acknowledge_eq(state: &mut CoordinatorState, player: &AudioPlayer) -> bool {
    let Some((request_id, settings)) = state.eq_in_flight.as_ref() else {
        return false;
    };
    let Some(result) = player
        .shared_state()
        .settings_runtime
        .eq_acknowledgement(*request_id)
    else {
        return false;
    };
    let settings = settings.clone();
    state.eq_in_flight = None;
    match result {
        Ok(()) => {
            apply_effective_field(&mut state.effective, &settings, SettingField::EqBands);
            if state.pending_eq.is_none() {
                set_eq_status(state, AudioSettingsApplyState::Applied, None);
            }
        }
        Err(error) => {
            if state.pending_eq.is_none() {
                set_eq_status(state, AudioSettingsApplyState::Failed, Some(error));
            }
        }
    }
    true
}

fn apply_eq_target(
    state: &mut CoordinatorState,
    player: &mut AudioPlayer,
    settings: EngineSettings,
    force: bool,
) -> Result<(), String> {
    let fir = settings.eq_enabled && settings.eq_type == EqType::Fir;
    if fir
        && !force
        && state
            .last_fir_apply
            .is_some_and(|at| at.elapsed() < FIR_PREVIEW_INTERVAL)
    {
        state.pending_eq = Some(settings);
        set_eq_status(state, AudioSettingsApplyState::Pending, None);
        return Ok(());
    }
    state.pending_eq = None;
    // Any previous receipt belongs to an obsolete winner, including a cancelled session.
    state.eq_in_flight = None;
    if let Err(error) = player.apply_eq_settings(&settings) {
        set_eq_status(state, AudioSettingsApplyState::Failed, Some(error.clone()));
        return Err(error);
    }
    if fir {
        state.last_fir_apply = Some(Instant::now());
    }
    state.eq_in_flight = Some((player.eq_request_id(), settings));
    set_eq_status(state, AudioSettingsApplyState::Pending, None);
    acknowledge_eq(state, player);
    Ok(())
}

fn reapply_active_eq_preview(
    state: &mut CoordinatorState,
    player: &mut AudioPlayer,
) -> Result<(), String> {
    let target = active_eq_settings(state);
    apply_eq_target(state, player, target, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::AudioDeviceInfo;
    use crate::settings::SettingsManager;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn unique_settings_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "audio-settings-coordinator-{}-{}-{}.json",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock should be after epoch")
                .as_nanos()
        ))
    }

    fn fixture(label: &str) -> (PathBuf, AudioSettingsCoordinator, Mutex<AudioPlayer>) {
        let path = unique_settings_path(label);
        let repository = Arc::new(Mutex::new(SettingsManager::with_defaults(
            path.clone(),
            EngineSettings::application_defaults(),
        )));
        let settings = repository.lock().get_settings();
        let coordinator = AudioSettingsCoordinator::new(repository);
        let player = AudioPlayer::new(settings).expect("player");
        (path, coordinator, Mutex::new(player))
    }

    fn coordinator_for_settings(settings: EngineSettings) -> AudioSettingsCoordinator {
        let path = unique_settings_path("device-volume-patch");
        let repository = Arc::new(Mutex::new(SettingsManager::with_defaults(path, settings)));
        AudioSettingsCoordinator::new(repository)
    }

    fn cleanup_settings_file(path: &std::path::Path) {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("could not remove settings test file {path:?}: {error}"),
        }
    }

    #[test]
    fn unrelated_commit_cannot_restore_stale_volume() {
        let (path, coordinator, player) = fixture("volume-regression");
        let volume_snapshot = coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    volume: Some(0.35),
                    ..EngineSettingsUpdate::default()
                },
                Some(0),
                None,
            )
            .expect("volume commit should succeed");
        let before_unrelated = coordinator.snapshot();
        let next = coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    preemptive_resample: Some(!before_unrelated.desired.preemptive_resample),
                    ..EngineSettingsUpdate::default()
                },
                Some(volume_snapshot.revision),
                None,
            )
            .expect("unrelated commit should succeed");

        assert!((next.desired.volume - 0.35).abs() < f32::EPSILON);
        assert!((next.effective.volume - 0.35).abs() < f32::EPSILON);
        assert!((player.lock().shared_state().volume() - 0.35).abs() < 1e-6);
        let persisted =
            crate::settings::load_or_create(&path, EngineSettings::application_defaults())
                .expect("settings should reload");
        assert!((persisted.volume - 0.35).abs() < f32::EPSILON);
        cleanup_settings_file(&path);
    }

    #[test]
    fn preemptive_resample_remains_desired_effective_divergent_until_acknowledged() {
        let (path, coordinator, player) = fixture("next-track-status");
        let before = coordinator.snapshot();
        let target = !before.desired.preemptive_resample;
        let committed = coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    preemptive_resample: Some(target),
                    ..EngineSettingsUpdate::default()
                },
                Some(before.revision),
                None,
            )
            .expect("next-track setting commit should succeed");

        assert_eq!(committed.desired.preemptive_resample, target);
        assert_eq!(
            committed.effective.preemptive_resample,
            before.effective.preemptive_resample
        );
        assert_eq!(
            committed
                .apply_status
                .get("preemptive_resample")
                .map(|status| status.state),
            Some(AudioSettingsApplyState::NextTrack)
        );
        let shared = player.lock().shared_state();
        shared
            .settings_runtime
            .next_track_applied
            .store(committed.revision, std::sync::atomic::Ordering::Release);
        assert!(coordinator.reconcile_runtime(&player.lock()));
        let applied = coordinator.snapshot();
        assert_eq!(applied.effective.preemptive_resample, target);
        assert_eq!(
            applied.apply_status["preemptive_resample"].state,
            AudioSettingsApplyState::Applied
        );
        assert!(applied.state_revision > committed.state_revision);
        assert!(!coordinator.reconcile_runtime(&player.lock()));
        cleanup_settings_file(&path);
    }

    #[test]
    fn late_load_receipt_does_not_apply_newer_fields() {
        let (path, coordinator, player) = fixture("late-load-receipt");
        let before = coordinator.snapshot();
        let first = coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    preemptive_resample: Some(!before.desired.preemptive_resample),
                    target_samplerate: Some(Some(96000)),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    target_samplerate: Some(Some(48000)),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        player
            .lock()
            .shared_state()
            .settings_runtime
            .next_track_applied
            .store(first.revision, std::sync::atomic::Ordering::Release);
        assert!(coordinator.reconcile_runtime(&player.lock()));
        let current = coordinator.snapshot();
        assert_eq!(
            current.effective.preemptive_resample,
            first.desired.preemptive_resample
        );
        assert_eq!(
            current.effective.target_samplerate,
            before.effective.target_samplerate
        );
        assert_eq!(
            current.apply_status["target_samplerate"].state,
            AudioSettingsApplyState::NextTrack
        );
        cleanup_settings_file(&path);
    }

    #[test]
    fn output_receipts_handle_stale_failure_and_successful_retry() {
        let (path, coordinator, player) = fixture("output-receipts");
        let before = coordinator.snapshot();
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    device_id: Some(Some(3)),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        let shared = player.lock().shared_state();
        let old_request = *shared.settings_runtime.output_requested.read();
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    device_id: Some(Some(4)),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        let request = *shared.settings_runtime.output_requested.read();
        assert!(shared.settings_runtime.requires_output_rebuild());
        shared
            .settings_runtime
            .acknowledge_output(old_request, Ok(()));
        assert!(!coordinator.reconcile_runtime(&player.lock()));
        assert_eq!(
            coordinator.snapshot().effective.device_id,
            before.effective.device_id
        );
        shared
            .settings_runtime
            .acknowledge_output(request, Err("device unavailable".to_string()));
        assert!(coordinator.reconcile_runtime(&player.lock()));
        assert_eq!(
            coordinator.snapshot().apply_status["device_id"].state,
            AudioSettingsApplyState::Failed
        );
        assert_eq!(
            coordinator.snapshot().effective.device_id,
            before.effective.device_id
        );
        shared.settings_runtime.acknowledge_output(request, Ok(()));
        assert!(coordinator.reconcile_runtime(&player.lock()));
        assert_eq!(coordinator.snapshot().effective.device_id, Some(4));
        assert_eq!(
            coordinator.snapshot().apply_status["device_id"].state,
            AudioSettingsApplyState::Applied
        );
        assert!(!shared.settings_runtime.requires_output_rebuild());
        cleanup_settings_file(&path);
    }

    #[test]
    fn subscribers_observe_preview_cancel_expiry_and_commit() {
        let path = unique_settings_path("snapshot-subscription");
        let repository = Arc::new(Mutex::new(SettingsManager::with_defaults(
            path.clone(),
            EngineSettings::application_defaults(),
        )));
        let mut player = Mutex::new(AudioPlayer::new(repository.lock().get_settings()).unwrap());
        let coordinator =
            AudioSettingsCoordinator::with_preview_ttl(repository, Duration::from_secs(60));
        let mut updates = coordinator.subscribe();
        let initial = updates.borrow_and_update().state_revision;
        coordinator
            .preview_volume(player.get_mut(), "cancel", 1, 0.2)
            .unwrap();
        assert!(updates.has_changed().unwrap());
        let preview = updates.borrow_and_update().clone();
        assert!(preview.state_revision > initial);
        assert!(preview.has_active_preview);
        coordinator
            .cancel_preview(player.get_mut(), "cancel")
            .unwrap();
        assert!(updates.has_changed().unwrap());
        let cancelled = updates.borrow_and_update().clone();
        assert!(!cancelled.has_active_preview);
        coordinator
            .preview_volume(player.get_mut(), "expire", 1, 0.3)
            .unwrap();
        updates.borrow_and_update();
        coordinator
            .state
            .lock()
            .volume_preview
            .as_mut()
            .unwrap()
            .updated_at = Instant::now() - Duration::from_secs(61);
        assert!(coordinator.expire_previews(player.get_mut()));
        assert!(updates.has_changed().unwrap());
        let expired = updates.borrow_and_update().clone();
        assert!(expired.state_revision > cancelled.state_revision);
        assert_eq!(expired.effective.volume, expired.desired.volume);
        assert!(!expired.has_active_preview);
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    volume: Some(0.4),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        assert!(updates.has_changed().unwrap());
        let committed = updates.borrow_and_update().clone();
        assert_eq!(committed.revision, 1);
        assert!(committed.state_revision > expired.state_revision);
        cleanup_settings_file(&path);
    }

    #[test]
    fn invalid_enum_and_numeric_patches_do_not_advance_revision() {
        let (path, coordinator, player) = fixture("validation");
        let before = coordinator.snapshot();

        let invalid_quality = coordinator.commit(
            &player,
            EngineSettingsUpdate {
                resample_quality: Some("fastest-ish".to_string()),
                ..EngineSettingsUpdate::default()
            },
            Some(before.revision),
            None,
        );
        assert!(matches!(
            invalid_quality,
            Err(AudioSettingsCommitError::Invalid(_))
        ));
        let invalid_drive = coordinator.commit(
            &player,
            EngineSettingsUpdate {
                saturation_drive: Some(3.0),
                ..EngineSettingsUpdate::default()
            },
            Some(before.revision),
            None,
        );
        assert!(matches!(
            invalid_drive,
            Err(AudioSettingsCommitError::Invalid(_))
        ));
        assert_eq!(coordinator.snapshot().revision, before.revision);
        cleanup_settings_file(&path);
    }

    #[test]
    fn stale_non_overlapping_patch_rebases_but_same_field_conflicts() {
        let (path, coordinator, player) = fixture("field-conflict");
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    volume: Some(0.4),
                    ..EngineSettingsUpdate::default()
                },
                Some(0),
                None,
            )
            .expect("first commit should succeed");
        let before_unrelated = coordinator.snapshot();
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    preemptive_resample: Some(!before_unrelated.desired.preemptive_resample),
                    ..EngineSettingsUpdate::default()
                },
                Some(0),
                None,
            )
            .expect("unrelated stale patch should rebase");

        let conflict = coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    volume: Some(0.8),
                    ..EngineSettingsUpdate::default()
                },
                Some(0),
                None,
            )
            .expect_err("same-field stale patch should conflict");
        match conflict {
            AudioSettingsCommitError::Conflict { fields, .. } => {
                assert_eq!(fields, vec!["volume".to_string()]);
            }
            other => panic!("unexpected error: {other}"),
        }
        cleanup_settings_file(&path);
    }

    #[test]
    fn preview_sequence_and_cancel_restore_committed_volume() {
        let (path, coordinator, mut player) = fixture("preview");
        let (accepted, previewed) = coordinator
            .preview_volume(player.get_mut(), "playerbar", 2, 0.2)
            .expect("preview should succeed");
        assert!(accepted);
        assert_eq!(previewed.state_revision, 1);
        let (accepted, stale) = coordinator
            .preview_volume(player.get_mut(), "playerbar", 1, 0.9)
            .expect("stale preview should be ignored");
        assert!(!accepted);
        assert!((stale.effective.volume - 0.2).abs() < f32::EPSILON);

        let restored = coordinator
            .cancel_preview(player.get_mut(), "playerbar")
            .expect("cancel should succeed");
        assert_eq!(restored.state_revision, 2);
        assert!((restored.effective.volume - restored.desired.volume).abs() < f32::EPSILON);
        assert!(
            (player.lock().shared_state().volume() - f64::from(restored.desired.volume)).abs()
                < 1e-6
        );
        let (accepted, after_cancel) = coordinator
            .preview_volume(player.get_mut(), "playerbar", 3, 0.1)
            .expect("late preview after cancel should be ignored");
        assert!(!accepted);
        assert!((after_cancel.effective.volume - after_cancel.desired.volume).abs() < f32::EPSILON);
        cleanup_settings_file(&path);
    }

    #[test]
    fn newer_volume_gesture_replaces_old_and_old_cannot_restore_it() {
        let (path, coordinator, mut player) = fixture("volume-winners");
        coordinator
            .preview_volume(player.get_mut(), "old", 1, 0.2)
            .unwrap();
        coordinator
            .preview_volume(player.get_mut(), "new", 1, 0.4)
            .unwrap();
        assert!((coordinator.snapshot().effective.volume - 0.4).abs() < f32::EPSILON);

        let cancelled_old = coordinator.cancel_preview(player.get_mut(), "old").unwrap();
        assert!((cancelled_old.effective.volume - 0.4).abs() < f32::EPSILON);
        let (accepted, delayed_old) = coordinator
            .preview_volume(player.get_mut(), "old", 2, 0.9)
            .unwrap();
        assert!(!accepted);
        assert!((delayed_old.effective.volume - 0.4).abs() < f32::EPSILON);

        let restored = coordinator.cancel_preview(player.get_mut(), "new").unwrap();
        assert!((restored.effective.volume - restored.desired.volume).abs() < f32::EPSILON);
        cleanup_settings_file(&path);
    }

    #[test]
    fn newer_eq_gesture_replaces_old_and_stale_gesture_cannot_restore_it() {
        let (path, coordinator, mut player) = fixture("eq-winners");
        coordinator
            .preview_equalizer(player.get_mut(), "a", 1, [2.0; 10], 3.0)
            .unwrap();
        coordinator
            .preview_equalizer(player.get_mut(), "b", 1, [4.0; 10], 6.0)
            .unwrap();
        let current = coordinator.snapshot();
        assert_eq!(current.effective.eq_preamp_db, 6.0);
        assert_eq!(current.effective.eq_bands.as_ref().unwrap()["31"], 4.0);
        let unchanged = coordinator.cancel_preview(player.get_mut(), "a").unwrap();
        assert_eq!(unchanged.effective.eq_preamp_db, 6.0);
        assert_eq!(unchanged.effective.eq_bands.as_ref().unwrap()["31"], 4.0);
        assert!(
            !coordinator
                .preview_equalizer(player.get_mut(), "a", 2, [8.0; 10], 9.0)
                .unwrap()
                .0
        );
        let restored = coordinator.cancel_preview(player.get_mut(), "b").unwrap();
        assert_eq!(
            restored.effective.eq_preamp_db,
            restored.desired.eq_preamp_db
        );
        assert_eq!(restored.effective.eq_bands, restored.desired.eq_bands);
        coordinator
            .preview_equalizer(player.get_mut(), "c", 1, [7.0; 10], 5.0)
            .unwrap();
        coordinator
            .state
            .lock()
            .eq_preview
            .as_mut()
            .unwrap()
            .updated_at = Instant::now() - DEFAULT_PREVIEW_TTL;
        assert!(coordinator.expire_previews(player.get_mut()));
        let expired = coordinator.snapshot();
        assert_eq!(expired.effective.eq_preamp_db, expired.desired.eq_preamp_db);
        assert_eq!(expired.effective.eq_bands, expired.desired.eq_bands);
        assert!(
            !coordinator
                .preview_equalizer(player.get_mut(), "c", 2, [9.0; 10], 9.0)
                .unwrap()
                .0
        );
        cleanup_settings_file(&path);
    }

    #[test]
    fn eq_ranges_and_disabled_preview_never_enable_processing() {
        let (path, coordinator, mut player) = fixture("eq-disabled");
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    eq_enabled: Some(false),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        let (_, snapshot) = coordinator
            .preview_equalizer(player.get_mut(), "range", 1, [15.0; 10], 12.0)
            .unwrap();
        assert!(!snapshot.effective.eq_enabled);
        assert!(!player.lock().lockfree_eq_params.read().enabled);
        assert_eq!(player.lock().lockfree_eq_preamp_params.gain(), 1.0);
        assert!(
            coordinator
                .preview_equalizer(player.get_mut(), "range", 2, [15.1; 10], 0.0)
                .is_err()
        );
        assert!(
            coordinator
                .preview_equalizer(player.get_mut(), "range", 2, [0.0; 10], 12.1)
                .is_err()
        );
        assert!(
            coordinator
                .preview_equalizer(player.get_mut(), "range", 2, [f64::NAN; 10], 0.0)
                .is_err()
        );
        cleanup_settings_file(&path);
    }

    #[test]
    fn fir_preview_coalesces_and_final_commit_builds_once_without_resurrection() {
        let (path, coordinator, mut player) = fixture("fir-coalescing");
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    eq_enabled: Some(true),
                    eq_type: Some("FIR".into()),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        let baseline = player.lock().eq_request_id();
        coordinator.state.lock().last_fir_apply = Some(Instant::now());
        for seq in 1..=20 {
            coordinator
                .preview_equalizer(player.get_mut(), "fir", seq, [seq as f64 / 2.0; 10], 2.0)
                .unwrap();
        }
        assert_eq!(player.lock().eq_request_id(), baseline);
        assert_eq!(
            coordinator.snapshot().apply_status["eq_bands"].state,
            AudioSettingsApplyState::Pending
        );
        let committed = coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    eq_bands: Some(
                        crate::config::EQ_BAND_KEYS
                            .into_iter()
                            .map(|key| (key.into(), 7.0))
                            .collect(),
                    ),
                    eq_preamp_db: Some(-4.0),
                    ..Default::default()
                },
                None,
                Some("fir"),
            )
            .unwrap();
        assert_eq!(player.lock().eq_request_id(), baseline + 1);
        assert_eq!(committed.desired.eq_preamp_db, -4.0);
        assert!(coordinator.state.lock().pending_eq.is_none());
        assert!(
            !coordinator
                .preview_equalizer(player.get_mut(), "fir", 21, [10.0; 10], 2.0)
                .unwrap()
                .0
        );
        coordinator.expire_previews(player.get_mut());
        assert_eq!(player.lock().eq_request_id(), baseline + 1);
        // An identical final commit must not build another FIR IR.
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    eq_preamp_db: Some(-4.0),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        assert_eq!(player.lock().eq_request_id(), baseline + 1);
        cleanup_settings_file(&path);
    }

    #[test]
    fn fir_cancel_discards_coalesced_values_and_old_receipts() {
        let (path, coordinator, mut player) = fixture("fir-cancel");
        coordinator
            .commit(
                &player,
                EngineSettingsUpdate {
                    eq_enabled: Some(true),
                    eq_type: Some("FIR".into()),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        let initial = player.lock().eq_request_id();
        coordinator.state.lock().last_fir_apply = Some(Instant::now() + Duration::from_secs(60));
        coordinator
            .preview_equalizer(player.get_mut(), "cancel-fir", 1, [3.0; 10], 4.0)
            .unwrap();
        assert!(coordinator.state.lock().pending_eq.is_some());
        assert_eq!(player.lock().eq_request_id(), initial);
        coordinator
            .cancel_preview(player.get_mut(), "cancel-fir")
            .unwrap();
        assert!(coordinator.state.lock().pending_eq.is_none());
        coordinator.state.lock().last_fir_apply = Some(Instant::now() - FIR_PREVIEW_INTERVAL);
        coordinator.expire_previews(player.get_mut());
        assert_eq!(player.lock().eq_request_id(), initial);
        assert!(
            !coordinator
                .preview_equalizer(player.get_mut(), "cancel-fir", 2, [6.0; 10], 8.0)
                .unwrap()
                .0
        );
        cleanup_settings_file(&path);
    }

    #[test]
    fn eq_receipts_preserve_verified_state_on_failure_and_reject_stale_requests() {
        use std::sync::atomic::Ordering;
        let (path, coordinator, player) = fixture("eq-receipts");
        let before = coordinator.snapshot();
        let shared = player.lock().shared_state();
        let request = shared
            .settings_runtime
            .eq_requested
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        let mut target = coordinator.state.lock().desired.clone();
        target.eq_preamp_db = 7.0;
        {
            let mut state = coordinator.state.lock();
            state.eq_in_flight = Some((request, target.clone()));
            set_eq_status(&mut state, AudioSettingsApplyState::Pending, None);
        }
        shared
            .settings_runtime
            .acknowledge_eq(request, Err("kernel build failed".into()));
        assert!(coordinator.reconcile_runtime(&player.lock()));
        assert_eq!(
            coordinator.snapshot().effective.eq_preamp_db,
            before.effective.eq_preamp_db
        );
        assert_eq!(
            coordinator.snapshot().apply_status["eq_preamp_db"].state,
            AudioSettingsApplyState::Failed
        );
        shared
            .settings_runtime
            .eq_requested
            .store(request + 1, Ordering::Release);
        coordinator.state.lock().eq_in_flight = Some((request + 1, target));
        shared.settings_runtime.acknowledge_eq(request, Ok(()));
        assert!(!coordinator.reconcile_runtime(&player.lock()));
        shared.settings_runtime.acknowledge_eq(request + 1, Ok(()));
        assert!(coordinator.reconcile_runtime(&player.lock()));
        assert_eq!(coordinator.snapshot().effective.eq_preamp_db, 7.0);
        cleanup_settings_file(&path);
    }

    #[test]
    fn eq_preview_orders_complete_curves_and_cancel_restores_desired_equalizer() {
        let (path, coordinator, mut player) = fixture("eq-preview");
        let mut preview_bands = [0.0; 10];
        preview_bands[5] = 3.0;
        let (accepted, previewed) = coordinator
            .preview_equalizer(player.get_mut(), "settings-eq", 2, preview_bands, 2.0)
            .expect("EQ preview should succeed");
        assert!(accepted);
        assert_eq!(
            previewed
                .effective
                .eq_bands
                .as_ref()
                .and_then(|bands| bands.get("1000")),
            Some(&3.0)
        );
        assert_eq!(previewed.effective.eq_preamp_db, 2.0);

        let (accepted, stale) = coordinator
            .preview_equalizer(player.get_mut(), "settings-eq", 1, [-4.0; 10], -3.0)
            .expect("stale EQ preview should be ignored");
        assert!(!accepted);
        assert_eq!(
            stale
                .effective
                .eq_bands
                .as_ref()
                .and_then(|bands| bands.get("1000")),
            Some(&3.0)
        );
        assert_eq!(stale.effective.eq_preamp_db, 2.0);

        let restored = coordinator
            .cancel_preview(player.get_mut(), "settings-eq")
            .expect("EQ preview cancel should succeed");
        assert_eq!(restored.effective.eq_bands, restored.desired.eq_bands);
        assert_eq!(
            restored.effective.eq_preamp_db,
            restored.desired.eq_preamp_db
        );
        cleanup_settings_file(&path);
    }

    #[test]
    fn expired_preview_restores_latest_desired_volume() {
        let path = unique_settings_path("preview-expiry");
        let repository = Arc::new(Mutex::new(SettingsManager::with_defaults(
            path.clone(),
            EngineSettings::application_defaults(),
        )));
        let settings = repository.lock().get_settings();
        let coordinator = AudioSettingsCoordinator::with_preview_ttl(repository, Duration::ZERO);
        let mut player = Mutex::new(AudioPlayer::new(settings).expect("player"));
        coordinator
            .preview_volume(player.get_mut(), "playerbar", 1, 0.1)
            .expect("preview should succeed");

        assert!(coordinator.expire_previews(player.get_mut()));
        let snapshot = coordinator.snapshot();
        assert!(!snapshot.has_active_preview);
        assert!((snapshot.effective.volume - snapshot.desired.volume).abs() < f32::EPSILON);
        let (accepted, late) = coordinator
            .preview_volume(player.get_mut(), "playerbar", 2, 0.9)
            .expect("late preview should be handled");
        assert!(!accepted);
        assert!((late.effective.volume - late.desired.volume).abs() < f32::EPSILON);
        cleanup_settings_file(&path);
    }

    fn device(id: usize, stable_id: Option<&str>, is_default: bool) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id,
            name: format!("Output {id}"),
            stable_id: stable_id.map(str::to_owned),
            is_default,
            sample_rate: Some(48_000),
        }
    }

    #[test]
    fn remembered_volume_patch_tracks_the_active_stable_endpoint() {
        let current = EngineSettings {
            device_id: Some(0),
            remember_device_volume: true,
            volume: 0.7,
            ..EngineSettings::default()
        };
        let mut update = EngineSettingsUpdate {
            volume: Some(0.42),
            ..Default::default()
        };

        let transition = prepare_output_update(
            &current,
            &mut update,
            &[device(0, Some("endpoint-a"), true)],
        );

        assert!(!transition.pause_before_switch);
        assert_eq!(update.device_volumes.unwrap()["endpoint-a"], 0.42);
    }

    #[test]
    fn output_switch_saves_old_volume_and_restores_the_target_memory() {
        let current = EngineSettings {
            device_id: Some(0),
            remember_device_volume: true,
            volume: 0.2,
            device_volumes: BTreeMap::from([("endpoint-b".into(), 0.8)]),
            ..EngineSettings::default()
        };
        let mut update = EngineSettingsUpdate {
            device_id: Some(Some(1)),
            ..Default::default()
        };

        let transition = prepare_output_update(
            &current,
            &mut update,
            &[
                device(0, Some("endpoint-a"), true),
                device(1, Some("endpoint-b"), false),
            ],
        );

        let volumes = update.device_volumes.unwrap();
        assert!(!transition.pause_before_switch);
        assert_eq!(update.volume, Some(0.8));
        assert_eq!(volumes["endpoint-a"], 0.2);
        assert_eq!(volumes["endpoint-b"], 0.8);
    }

    #[test]
    fn default_output_change_saves_outgoing_volume_and_restores_followed_endpoint() {
        let settings = EngineSettings {
            device_id: None,
            remember_device_volume: true,
            volume: 0.34,
            device_volumes: BTreeMap::from([("endpoint-b".into(), 0.76)]),
            ..EngineSettings::default()
        };
        let coordinator = coordinator_for_settings(settings);

        let patch = coordinator
            .plan_default_output_change(Some("endpoint-a"), Some("endpoint-b"))
            .and_then(|plan| plan.volume_update)
            .expect("a default endpoint change should produce a settings patch");

        assert_eq!(patch.volume, Some(0.76));
        let volumes = patch.device_volumes.unwrap();
        assert_eq!(volumes["endpoint-a"], 0.34);
        assert_eq!(volumes["endpoint-b"], 0.76);
    }

    #[test]
    fn default_output_change_saves_old_volume_even_when_new_identity_is_ambiguous() {
        let settings = EngineSettings {
            device_id: None,
            remember_device_volume: true,
            volume: 0.41,
            ..EngineSettings::default()
        };
        let coordinator = coordinator_for_settings(settings);

        let patch = coordinator
            .plan_default_output_change(Some("endpoint-a"), None)
            .and_then(|plan| plan.volume_update)
            .expect("the outgoing endpoint remains identifiable");

        assert_eq!(patch.volume, Some(0.41));
        assert_eq!(patch.device_volumes.unwrap()["endpoint-a"], 0.41);
    }

    #[test]
    fn pinned_output_does_not_follow_system_default_changes() {
        let settings = EngineSettings {
            device_id: Some(2),
            remember_device_volume: true,
            ..EngineSettings::default()
        };
        let coordinator = coordinator_for_settings(settings);
        assert!(
            coordinator
                .plan_default_output_change(Some("endpoint-a"), Some("endpoint-b"))
                .is_none()
        );
    }

    #[test]
    fn first_visit_keeps_current_volume_and_pause_only_applies_to_a_changed_endpoint() {
        let current = EngineSettings {
            device_id: Some(0),
            remember_device_volume: true,
            pause_on_device_switch: true,
            volume: 0.36,
            ..EngineSettings::default()
        };
        let devices = [
            device(0, Some("endpoint-a"), true),
            device(1, Some("endpoint-b"), false),
        ];
        let mut update = EngineSettingsUpdate {
            device_id: Some(Some(1)),
            ..Default::default()
        };

        let transition = prepare_output_update(&current, &mut update, &devices);
        assert!(transition.changed);
        assert!(transition.pause_before_switch);
        let volumes = update.device_volumes.unwrap();
        assert_eq!(update.volume, None);
        assert_eq!(volumes["endpoint-a"], 0.36);
        assert_eq!(volumes["endpoint-b"], 0.36);

        let mut same_endpoint_update = EngineSettingsUpdate {
            device_id: Some(Some(1)),
            ..Default::default()
        };
        let same_endpoint = prepare_output_update(
            &current,
            &mut same_endpoint_update,
            &[
                device(0, Some("same-endpoint"), true),
                device(1, Some("same-endpoint"), false),
            ],
        );
        assert!(!same_endpoint.changed);
        assert!(!same_endpoint.pause_before_switch);
    }

    #[test]
    fn duplicate_names_without_stable_ids_are_not_used_for_volume_memory() {
        let current = EngineSettings {
            device_id: Some(0),
            remember_device_volume: true,
            volume: 0.4,
            ..EngineSettings::default()
        };
        let mut update = EngineSettingsUpdate {
            volume: Some(0.5),
            ..Default::default()
        };

        prepare_output_update(
            &current,
            &mut update,
            &[device(0, None, true), device(1, None, false)],
        );

        assert!(update.device_volumes.is_none());
    }
}
