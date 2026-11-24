use super::remote::{Configuration, Remote};
use anyhow::Result;
use std::collections::BTreeMap;
use sumi_app::{application::AppServices, settings::PersistentSettingsUpdate};
#[derive(Clone)]
pub(super) struct Values {
    pub loudness_enabled: bool,
    pub use_next_prefetch: bool,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
}
#[derive(Clone)]
pub(super) struct Device {
    pub id: usize,
    pub name: String,
    pub is_default: bool,
}
#[derive(Clone)]
struct ApplyStatus {
    state: sumi_app::audio_settings::AudioSettingsApplyState,
    message: Option<String>,
}
#[derive(Clone)]
pub(super) struct Snapshot {
    revision: u64,
    pub desired: Values,
    apply_status: BTreeMap<String, ApplyStatus>,
}
impl Snapshot {
    pub fn description(&self, field: &str, description: &str) -> String {
        let status =
            self.apply_status
                .get(field)
                .and_then(|status| match status.state {
                    sumi_app::audio_settings::AudioSettingsApplyState::Failed => {
                        Some(status.message.as_deref().unwrap_or(crate::tr!(
                            "settings.not_active_yet_check_the_audio_output"
                        )))
                    }
                    sumi_app::audio_settings::AudioSettingsApplyState::NextTrack => {
                        Some(crate::tr!("settings.will_apply_when_the_next_track_starts"))
                    }
                    sumi_app::audio_settings::AudioSettingsApplyState::RestartOutput => Some(
                        crate::tr!("settings.will_apply_when_the_audio_output_reopens"),
                    ),
                    _ => None,
                });
        status.map_or_else(
            || description.to_owned(),
            |status| format!("{description}\n{status}"),
        )
    }
    fn from_domain(value: sumi_app::audio_settings::AudioSettingsSnapshot) -> Self {
        Self {
            revision: value.revision,
            desired: Values {
                loudness_enabled: value.desired.loudness_enabled,
                use_next_prefetch: value.desired.use_next_prefetch,
                device_id: value.desired.device_id,
                exclusive_mode: value.desired.exclusive_mode,
            },
            apply_status: value
                .apply_status
                .into_iter()
                .map(|(k, v)| {
                    (
                        k,
                        ApplyStatus {
                            state: v.state,
                            message: v.message,
                        },
                    )
                })
                .collect(),
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum Change {
    Loudness(bool),
    Prefetch(bool),
    Device(Option<usize>),
    Exclusive(bool),
}
impl Change {
    fn patch(self) -> PersistentSettingsUpdate {
        let mut patch = PersistentSettingsUpdate::default();
        match self {
            Self::Loudness(v) => patch.loudness_enabled = Some(v),
            Self::Prefetch(v) => patch.use_next_prefetch = Some(v),
            Self::Device(v) => patch.device_id = Some(v),
            Self::Exclusive(v) => patch.exclusive_mode = Some(v),
        }
        patch
    }
}
pub(super) type AudioSettings = Remote<Audio>;
#[derive(Clone)]
pub(super) struct Audio {
    pub snapshot: Snapshot,
    pub devices: Vec<Device>,
}
impl Configuration for Audio {
    type Change = Change;
    const TOPIC: u16 = crate::updates::SETTINGS;
    async fn load(app: &AppServices) -> Result<Self> {
        let snapshot = Snapshot::from_domain(app.settings().snapshot()?.result().await?);
        let devices = app
            .effects()
            .devices()?
            .result()
            .await?
            .into_iter()
            .map(|d| Device {
                id: d.id,
                name: d.name,
                is_default: d.is_default,
            })
            .collect();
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
            snapshot: Snapshot::from_domain(snapshot),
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
