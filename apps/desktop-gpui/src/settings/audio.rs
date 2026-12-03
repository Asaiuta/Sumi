use crate::service_config::{Configuration, ServiceConfig};
use anyhow::Result;
use sumi_application::{
    application::AppServices,
    audio_settings::{AudioSettingsApplyState, AudioSettingsSnapshot},
    config::EngineSettingsUpdate,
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
    Exclusive(bool),
}
impl Change {
    fn patch(self) -> EngineSettingsUpdate {
        let mut patch = EngineSettingsUpdate::default();
        match self {
            Self::Loudness(v) => patch.loudness_enabled = Some(v),
            Self::Prefetch(v) => patch.use_next_prefetch = Some(v),
            Self::Device(v) => patch.device_id = Some(v),
            Self::Exclusive(v) => patch.exclusive_mode = Some(v),
        }
        patch
    }
}
pub(super) type AudioSettings = ServiceConfig<Audio>;
#[derive(Clone)]
pub(super) struct Audio {
    pub snapshot: Snapshot,
    pub devices: Vec<Device>,
}
impl Configuration for Audio {
    type Change = Change;
    const TOPIC: u16 = crate::updates::SETTINGS;
    async fn load(app: &AppServices) -> Result<Self> {
        let snapshot = app.settings().snapshot()?.result().await?;
        let devices = app.playback().devices()?.result().await?;
        Ok(Self { snapshot, devices })
    }
    async fn commit(&self, app: &AppServices, change: Change) -> Result<Self> {
        let snapshot = app
            .settings()
            .commit(change.patch(), Some(self.snapshot.revision), None)?
            .result()
            .await?
            .map_err(|e| anyhow::anyhow!(crate::i18n::error(&e)))?;
        Ok(Self {
            snapshot,
            devices: self.devices.clone(),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_device_clear_preserves_other_fields() {
        let patch = Change::Device(None).patch();
        assert_eq!(patch.device_id, Some(None));
        assert_eq!(patch.loudness_enabled, None);
        assert_eq!(patch.exclusive_mode, None);
        assert_eq!(
            Change::Loudness(false).patch().loudness_enabled,
            Some(false)
        );
    }
}
