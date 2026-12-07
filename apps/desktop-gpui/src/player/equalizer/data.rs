//! EQ presentation values and bounded service operations; persistence stays in sumi-application.
use crate::service_config::Configuration;
use anyhow::Result;
use std::{
    convert::Infallible,
    sync::atomic::{AtomicU64, Ordering},
};
use sumi_application::{
    application::{AppServices, settings::PreviewPatch},
    audio_settings::AudioSettingsSnapshot,
    config::EngineSettingsUpdate,
    config::{EQ_BAND_KEYS, EQ_PRESETS},
};

#[derive(Clone)]
pub(super) struct Settings(pub AudioSettingsSnapshot);
impl Configuration for Settings {
    type Change = Infallible;
    const TOPIC: u32 = crate::updates::SETTINGS;
    async fn load(app: &AppServices) -> Result<Self> {
        Ok(Self(app.settings().snapshot()?.result().await?))
    }
    async fn commit(&self, _: &AppServices, change: Infallible) -> Result<Self> {
        match change {}
    }
    fn apply(&mut self, change: &Infallible) {
        match *change {}
    }
    fn same_field(left: &Infallible, _: &Infallible) -> bool {
        match *left {}
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Curve {
    pub bands: [f64; 10],
    pub preamp: f64,
}
impl Curve {
    pub fn from_settings(snapshot: &AudioSettingsSnapshot) -> Self {
        Self {
            bands: EQ_BAND_KEYS.map(|key| {
                snapshot
                    .desired
                    .eq_bands
                    .as_ref()
                    .and_then(|bands| bands.get(key))
                    .copied()
                    .unwrap_or(0.)
            }),
            preamp: snapshot.desired.eq_preamp_db,
        }
    }
    pub fn patch(self) -> EngineSettingsUpdate {
        EngineSettingsUpdate {
            eq_bands: Some(
                EQ_BAND_KEYS
                    .into_iter()
                    .zip(self.bands)
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            ),
            eq_preamp_db: Some(self.preamp),
            ..Default::default()
        }
    }
    pub fn preset(self) -> usize {
        EQ_PRESETS
            .iter()
            .position(|preset| {
                preset
                    .gains
                    .iter()
                    .zip(self.bands)
                    .all(|(a, b)| (a - b).abs() < 0.01)
            })
            .unwrap_or(EQ_PRESETS.len())
    }
    pub fn value(self, index: usize) -> f64 {
        if index == 0 {
            self.preamp
        } else {
            self.bands[index - 1]
        }
    }
    pub fn set(&mut self, index: usize, ratio: f32) {
        let limit = limit(index);
        let value = (f64::from(ratio.clamp(0., 1.)) * 2. * limit - limit).round();
        if index == 0 {
            self.preamp = value;
        } else {
            self.bands[index - 1] = value;
        }
    }
    pub fn ratio(self, index: usize) -> f32 {
        ((self.value(index) / limit(index) + 1.) / 2.) as f32
    }
}
pub(super) fn limit(index: usize) -> f64 {
    if index == 0 { 12. } else { 15. }
}

pub(super) struct Gesture {
    pub session: String,
    pub seq: u64,
    pub revision: u64,
    pub renewed: bool,
}
impl Gesture {
    pub fn new(revision: u64) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            session: format!(
                "native-eq-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ),
            seq: 0,
            revision,
            renewed: false,
        }
    }
}

pub(super) enum Edit {
    Preview {
        session: String,
        seq: u64,
        curve: Curve,
    },
    Commit {
        revision: u64,
        session: Option<String>,
        patch: Box<EngineSettingsUpdate>,
    },
    Cancel(String),
}
pub(super) struct Reply {
    pub snapshot: AudioSettingsSnapshot,
    pub accepted: bool,
    pub error: Option<crate::i18n::Message>,
}
impl Edit {
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Preview { .. })
    }
    pub async fn run(self, app: AppServices) -> Result<Reply> {
        let settings = app.settings();
        match self {
            Self::Preview {
                session,
                seq,
                curve,
            } => {
                let value = settings
                    .preview(
                        session,
                        seq,
                        PreviewPatch::Equalizer {
                            bands: curve.bands,
                            preamp_db: curve.preamp,
                        },
                    )?
                    .result()
                    .await?;
                Ok(Reply {
                    snapshot: value.snapshot,
                    accepted: value.accepted,
                    error: None,
                })
            }
            Self::Cancel(session) => Ok(Reply {
                snapshot: settings.cancel_preview(session)?.result().await?,
                accepted: true,
                error: None,
            }),
            Self::Commit {
                revision,
                session,
                patch,
            } => {
                let result = match settings.commit(*patch, Some(revision), session.clone()) {
                    Ok(ticket) => ticket
                        .result()
                        .await
                        .map_err(anyhow::Error::from)
                        .and_then(|result| result.map_err(|error| anyhow::anyhow!("{error}"))),
                    Err(error) => Err(error.into()),
                };
                match result {
                    Ok(snapshot) => Ok(Reply {
                        snapshot,
                        accepted: true,
                        error: None,
                    }),
                    Err(error) => {
                        // The final patch was not accepted. Explicitly unwind the gesture,
                        // then display the authoritative snapshot instead of optimistic values.
                        let snapshot = if let Some(session) = session {
                            settings.cancel_preview(session)?.result().await?
                        } else {
                            settings.snapshot()?.result().await?
                        };
                        Ok(Reply {
                            snapshot,
                            accepted: false,
                            error: Some(crate::i18n::error(&error)),
                        })
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preamp_does_not_change_preset_identity_and_commit_is_explicit() {
        let curve = Curve {
            bands: EQ_PRESETS[1].gains,
            preamp: -6.,
        };
        assert_eq!(curve.preset(), 1);
        let patch = curve.patch();
        assert_eq!(patch.eq_preamp_db, Some(-6.));
        assert_eq!(patch.eq_bands.unwrap().len(), 10);
        assert!(patch.eq_enabled.is_none());
        assert!(patch.eq_type.is_none());
        assert!(patch.preamp_db.is_none());
    }
    #[test]
    fn controls_cover_bipolar_ranges_without_changing_other_columns() {
        let mut curve = Curve::default();
        curve.set(0, 0.);
        curve.set(1, 1.);
        curve.set(10, 0.5);
        assert_eq!(curve.preamp, -12.);
        assert_eq!(curve.bands, [15., 0., 0., 0., 0., 0., 0., 0., 0., 0.]);
        for index in 0..11 {
            assert_eq!(
                (curve.ratio(index) * 2. - 1.) as f64 * limit(index),
                curve.value(index)
            );
        }
    }
}
