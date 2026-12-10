use crate::service_config::{Configuration, EditMode, ServiceConfig};
use anyhow::Result;
use sumi_application::{
    application::AppServices,
    audio_settings::{AudioSettingsApplyState, AudioSettingsSnapshot},
    config::{EngineSettingsUpdate, TransitionMode},
    player::AudioDeviceInfo,
};

pub(super) type Snapshot = AudioSettingsSnapshot;
pub(super) type Device = AudioDeviceInfo;

pub(super) fn description(snapshot: &Snapshot, field: &str, description: &str) -> String {
    let status = snapshot
        .apply_status
        .get(field)
        .and_then(|status| match status.state {
            AudioSettingsApplyState::Failed => Some(
                status
                    .message
                    .as_deref()
                    .unwrap_or(crate::tr!("settings.not_active_yet_check_the_audio_output")),
            ),
            AudioSettingsApplyState::NextTrack => {
                Some(crate::tr!("settings.will_apply_when_the_next_track_starts"))
            }
            AudioSettingsApplyState::RestartOutput => Some(crate::tr!(
                "settings.will_apply_when_the_audio_output_reopens"
            )),
            _ => None,
        });
    status.map_or_else(
        || description.to_owned(),
        |status| format!("{description}\n{status}"),
    )
}
#[derive(Clone, Copy)]
pub(super) enum Change {
    Loudness(bool),
    Prefetch(bool),
    Device(Option<usize>),
    RememberDeviceVolume(bool),
    PauseOnDeviceSwitch(bool),
    Exclusive(bool),
    FadeEnabled(bool),
    FadeDurationMs(u32),
    TransitionMode(TransitionMode),
    CrossfadeDurationMs(u32),
}
impl Change {
    fn patch(self) -> EngineSettingsUpdate {
        let mut patch = EngineSettingsUpdate::default();
        match self {
            Self::Loudness(v) => patch.loudness_enabled = Some(v),
            Self::Prefetch(v) => patch.use_next_prefetch = Some(v),
            Self::Device(v) => patch.device_id = Some(v),
            Self::RememberDeviceVolume(v) => patch.remember_device_volume = Some(v),
            Self::PauseOnDeviceSwitch(v) => patch.pause_on_device_switch = Some(v),
            Self::Exclusive(v) => patch.exclusive_mode = Some(v),
            Self::FadeEnabled(v) => patch.fade_enabled = Some(v),
            Self::FadeDurationMs(v) => patch.fade_duration_ms = Some(v),
            Self::TransitionMode(v) => patch.transition_mode = Some(v),
            Self::CrossfadeDurationMs(v) => patch.crossfade_duration_ms = Some(v),
        }
        patch
    }
}
pub(super) type AudioSettings = ServiceConfig<Audio>;
#[derive(Clone)]
pub(super) struct Audio {
    pub snapshot: Snapshot,
}
impl Configuration for Audio {
    type Change = Change;
    const TOPIC: u32 = crate::updates::SETTINGS;
    const EDIT_MODE: EditMode = EditMode::Draft;
    async fn load(app: &AppServices) -> Result<Self> {
        let snapshot = app.settings().snapshot()?.result().await?;
        Ok(Self { snapshot })
    }
    async fn commit(&self, app: &AppServices, change: Change) -> Result<Self> {
        let snapshot = app
            .settings()
            .commit(change.patch(), Some(self.snapshot.revision), None)?
            .result()
            .await?
            .map_err(|e| anyhow::anyhow!(crate::i18n::error(&e)))?;
        Ok(Self { snapshot })
    }
    fn apply(&mut self, change: &Change) {
        let desired = &mut self.snapshot.desired;
        match *change {
            Change::Loudness(value) => desired.loudness.enabled = value,
            Change::Prefetch(value) => desired.use_next_prefetch = value,
            Change::Device(value) => desired.device_id = value,
            Change::RememberDeviceVolume(value) => desired.remember_device_volume = value,
            Change::PauseOnDeviceSwitch(value) => desired.pause_on_device_switch = value,
            Change::Exclusive(value) => desired.exclusive_mode = value,
            Change::FadeEnabled(value) => desired.fade_enabled = value,
            Change::FadeDurationMs(value) => desired.fade_duration_ms = value,
            Change::TransitionMode(value) => desired.transition_mode = value,
            Change::CrossfadeDurationMs(value) => desired.crossfade_duration_ms = value,
        }
    }
    fn same_field(left: &Change, right: &Change) -> bool {
        std::mem::discriminant(left) == std::mem::discriminant(right)
    }
}

/// Device discovery has its own request lane; settings invalidations never enumerate outputs.
#[derive(Clone)]
pub(super) struct Devices(pub Vec<Device>);
pub(super) type DeviceList = ServiceConfig<Devices>;
impl Configuration for Devices {
    type Change = std::convert::Infallible;
    const TOPIC: u32 = 0;
    const EDIT_MODE: EditMode = EditMode::Draft;
    async fn load(app: &AppServices) -> Result<Self> {
        Ok(Self(app.playback().devices()?.result().await?))
    }
    async fn commit(&self, _: &AppServices, change: Self::Change) -> Result<Self> {
        match change {}
    }
    fn apply(&mut self, change: &Self::Change) {
        match *change {}
    }
    fn same_field(left: &Self::Change, _: &Self::Change) -> bool {
        match *left {}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_assignments_match_engine_patches_without_claiming_runtime_application() {
        let defaults = sumi_application::config::EngineSettings::default();
        let initial = Audio {
            snapshot: Snapshot {
                revision: 7,
                state_revision: 19,
                desired: defaults.clone(),
                effective: defaults,
                apply_status: Default::default(),
                has_active_preview: false,
            },
        };
        for change in [
            Change::Loudness(true),
            Change::Prefetch(false),
            Change::Device(Some(2)),
            Change::Device(None),
            Change::RememberDeviceVolume(true),
            Change::PauseOnDeviceSwitch(true),
            Change::Exclusive(true),
            Change::FadeEnabled(true),
            Change::FadeDurationMs(500),
            Change::TransitionMode(TransitionMode::Crossfade),
            Change::CrossfadeDurationMs(750),
        ] {
            let mut expected = initial.clone();
            expected
                .snapshot
                .desired
                .apply_update(change.patch())
                .unwrap();
            let mut draft = initial.clone();
            draft.apply(&change);
            assert_eq!(
                serde_json::to_value(&draft.snapshot).unwrap(),
                serde_json::to_value(&expected.snapshot).unwrap(),
            );
        }
    }

    #[test]
    fn explicit_device_clear_preserves_other_fields() {
        let patch = Change::Device(None).patch();
        assert_eq!(patch.device_id, Some(None));
        assert_eq!(patch.remember_device_volume, None);
        assert_eq!(patch.pause_on_device_switch, None);
        assert_eq!(patch.loudness_enabled, None);
        assert_eq!(patch.exclusive_mode, None);
        assert_eq!(patch.fade_enabled, None);
        assert_eq!(patch.fade_duration_ms, None);
        assert_eq!(patch.crossfade_duration_ms, None);
        assert_eq!(
            Change::Loudness(false).patch().loudness_enabled,
            Some(false)
        );
    }
}
