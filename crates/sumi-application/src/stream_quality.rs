//! User quality choices and provider-qualified stream facts.
use crate::{TrackId, track_metadata::KugouQuality};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityPreference {
    Standard,
    Higher,
    Exhigh,
    Lossless,
    Hires,
    NcmSurround,
    NcmSpatial,
    NcmMaster,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NcmQuality {
    Standard,
    Higher,
    Exhigh,
    Lossless,
    Hires,
    Jyeffect,
    Sky,
    Jymaster,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QqQuality {
    Aac,
    Mp3_128,
    Mp3_320,
    Flac,
    HiRes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider", content = "level", rename_all = "snake_case")]
pub enum StreamQuality {
    Ncm(NcmQuality),
    Qq(QqQuality),
    Kugou(KugouQuality),
}

impl NcmQuality {
    pub const DESCENDING: [Self; 8] = [
        Self::Jymaster,
        Self::Sky,
        Self::Jyeffect,
        Self::Hires,
        Self::Lossless,
        Self::Exhigh,
        Self::Higher,
        Self::Standard,
    ];

    pub fn parse(value: &str) -> Option<Self> {
        Self::DESCENDING
            .into_iter()
            .find(|quality| quality.code().eq_ignore_ascii_case(value))
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Higher => "higher",
            Self::Exhigh => "exhigh",
            Self::Lossless => "lossless",
            Self::Hires => "hires",
            Self::Jyeffect => "jyeffect",
            Self::Sky => "sky",
            Self::Jymaster => "jymaster",
        }
    }

    /// NetEase's requested-level fallback order, not a cross-provider ranking.
    pub fn rank(self) -> usize {
        match self {
            Self::Jymaster => 0,
            Self::Sky => 1,
            Self::Jyeffect => 2,
            Self::Hires => 3,
            Self::Lossless => 4,
            Self::Exhigh => 5,
            Self::Higher => 6,
            Self::Standard => 7,
        }
    }

    pub fn fallback(self) -> &'static [Self] {
        &Self::DESCENDING[self.rank()..]
    }
}

impl QualityPreference {
    pub const COMMON: [Self; 5] = [
        Self::Standard,
        Self::Higher,
        Self::Exhigh,
        Self::Lossless,
        Self::Hires,
    ];

    pub fn from_ncm(quality: NcmQuality) -> Self {
        match quality {
            NcmQuality::Standard => Self::Standard,
            NcmQuality::Higher => Self::Higher,
            NcmQuality::Exhigh => Self::Exhigh,
            NcmQuality::Lossless => Self::Lossless,
            NcmQuality::Hires => Self::Hires,
            NcmQuality::Jyeffect => Self::NcmSurround,
            NcmQuality::Sky => Self::NcmSpatial,
            NcmQuality::Jymaster => Self::NcmMaster,
        }
    }

    pub fn ncm(self) -> NcmQuality {
        match self {
            Self::Standard => NcmQuality::Standard,
            Self::Higher => NcmQuality::Higher,
            Self::Exhigh => NcmQuality::Exhigh,
            Self::Lossless => NcmQuality::Lossless,
            Self::Hires => NcmQuality::Hires,
            Self::NcmSurround => NcmQuality::Jyeffect,
            Self::NcmSpatial => NcmQuality::Sky,
            Self::NcmMaster => NcmQuality::Jymaster,
        }
    }

    pub fn qq(self) -> Option<QqQuality> {
        Some(match self {
            Self::Standard => QqQuality::Mp3_128,
            Self::Higher | Self::Exhigh => QqQuality::Mp3_320,
            Self::Lossless => QqQuality::Flac,
            Self::Hires => QqQuality::HiRes,
            Self::NcmSurround | Self::NcmSpatial | Self::NcmMaster => return None,
        })
    }

    pub fn kugou(self) -> Option<KugouQuality> {
        Some(match self {
            Self::Standard => KugouQuality::K128,
            Self::Higher | Self::Exhigh => KugouQuality::K320,
            Self::Lossless => KugouQuality::Flac,
            Self::Hires => KugouQuality::Flac24,
            Self::NcmSurround | Self::NcmSpatial | Self::NcmMaster => return None,
        })
    }

    pub fn supports(self, track: TrackId) -> bool {
        match track {
            TrackId::Ncm(_) => true,
            TrackId::Qq(_) => self.qq().is_some(),
            TrackId::Kugou(_) => self.kugou().is_some(),
        }
    }

    pub fn allowed_by(self, ceiling: Option<NcmQuality>) -> bool {
        ceiling.is_none_or(|ceiling| self.ncm().rank() >= ceiling.rank())
    }
}

impl QqQuality {
    pub fn rank(self) -> usize {
        match self {
            Self::HiRes => 0,
            Self::Flac => 1,
            Self::Mp3_320 => 2,
            Self::Mp3_128 => 3,
            Self::Aac => 4,
        }
    }
}

impl StreamQuality {
    pub fn matches_track(self, track: TrackId) -> bool {
        matches!(
            (self, track),
            (Self::Ncm(_), TrackId::Ncm(_))
                | (Self::Qq(_), TrackId::Qq(_))
                | (Self::Kugou(_), TrackId::Kugou(_))
        )
    }

    pub fn satisfies(self, requested: QualityPreference) -> bool {
        match self {
            Self::Ncm(quality) => quality.rank() <= requested.ncm().rank(),
            Self::Qq(quality) => requested
                .qq()
                .is_some_and(|minimum| quality.rank() <= minimum.rank()),
            Self::Kugou(quality) => requested
                .kugou()
                .is_some_and(|minimum| quality.rank() >= minimum.rank()),
        }
    }

    /// Only compare qualities belonging to the same track/provider.
    pub fn selection_rank(self) -> usize {
        match self {
            Self::Ncm(quality) => quality.rank(),
            Self::Qq(quality) => quality.rank(),
            Self::Kugou(quality) => (KugouQuality::Flac24.rank() - quality.rank()) as usize,
        }
    }

    pub fn is_lossless(self) -> bool {
        matches!(
            self,
            Self::Ncm(NcmQuality::Lossless | NcmQuality::Hires)
                | Self::Qq(QqQuality::Flac | QqQuality::HiRes)
                | Self::Kugou(KugouQuality::Flac | KugouQuality::Flac24)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_quality_satisfies_preferences_without_string_aliases() {
        assert!(StreamQuality::Qq(QqQuality::Mp3_320).satisfies(QualityPreference::Exhigh));
        assert!(StreamQuality::Kugou(KugouQuality::K320).satisfies(QualityPreference::Higher));
        assert!(!StreamQuality::Qq(QqQuality::Mp3_128).satisfies(QualityPreference::Higher));
        assert!(!StreamQuality::Qq(QqQuality::HiRes).satisfies(QualityPreference::NcmMaster));
        assert!(
            !StreamQuality::Kugou(KugouQuality::Flac24).satisfies(QualityPreference::NcmSpatial)
        );
        assert!(StreamQuality::Ncm(NcmQuality::Sky).satisfies(QualityPreference::NcmSurround));
    }

    #[test]
    fn persisted_quality_preserves_provider_identity_and_rejects_untyped_strings() {
        let quality = StreamQuality::Qq(QqQuality::HiRes);
        let json = serde_json::to_string(&quality).unwrap();
        assert_eq!(
            serde_json::from_str::<StreamQuality>(&json).unwrap(),
            quality
        );
        assert!(serde_json::from_str::<StreamQuality>("\"hi-res\"").is_err());
        assert!(!quality.matches_track(TrackId::Ncm(1)));
    }
}
