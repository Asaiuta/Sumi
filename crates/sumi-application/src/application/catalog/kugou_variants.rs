use crate::TrackId;
use crate::track_metadata::{KugouQuality, KugouQualityHash};

/// One quality variant reported by a Kugou endpoint, before hash validation.
pub(super) struct KugouVariant {
    pub quality: KugouQuality,
    pub hash: Option<String>,
    pub size_bytes: Option<f64>,
}

pub(super) struct KugouVariants {
    pub hashes: Vec<KugouQualityHash>,
    pub display_label: Option<String>,
}

impl KugouVariants {
    pub fn from_variants(variants: impl IntoIterator<Item = KugouVariant>) -> Self {
        let mut hashes = Vec::new();
        let mut displayed: Option<KugouQuality> = None;
        for variant in variants {
            let Some(TrackId::Kugou(hash)) = variant
                .hash
                .as_deref()
                .and_then(|hash| TrackId::from_parts("kugou", hash))
            else {
                continue;
            };
            hashes.push(KugouQualityHash {
                quality: variant.quality,
                hash,
            });
            // Playback can try a valid hash without a reported size. A display
            // badge additionally requires evidence that this variant has audio.
            if variant
                .size_bytes
                .is_some_and(|size| size.is_finite() && size > 0.0)
                && displayed.is_none_or(|quality| variant.quality.rank() > quality.rank())
            {
                displayed = Some(variant.quality);
            }
        }
        Self {
            hashes,
            display_label: displayed.map(|quality| quality.display_label().to_owned()),
        }
    }
}

impl KugouQuality {
    fn display_label(self) -> &'static str {
        match self {
            Self::K128 => "LQ",
            Self::K320 => "HQ",
            Self::Flac => "Lossless",
            Self::Flac24 => "Hi-Res",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_hashes_and_display_badges_use_distinct_evidence() {
        let variants = KugouVariants::from_variants([
            KugouVariant {
                quality: KugouQuality::Flac24,
                hash: Some("00000000000000000000000000000004".into()),
                size_bytes: None,
            },
            KugouVariant {
                quality: KugouQuality::Flac,
                hash: Some("not-a-hash".into()),
                size_bytes: Some(200.0),
            },
            KugouVariant {
                quality: KugouQuality::K128,
                hash: Some("00000000000000000000000000000001".into()),
                size_bytes: Some(100.0),
            },
            KugouVariant {
                quality: KugouQuality::K320,
                hash: Some("00000000000000000000000000000002".into()),
                size_bytes: Some(0.0),
            },
        ]);

        assert_eq!(variants.display_label.as_deref(), Some("LQ"));
        assert_eq!(
            variants
                .hashes
                .iter()
                .map(|variant| variant.quality)
                .collect::<Vec<_>>(),
            [KugouQuality::Flac24, KugouQuality::K128, KugouQuality::K320]
        );
    }
}
