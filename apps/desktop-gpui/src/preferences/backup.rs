//! Versioned, bounded presentation backup. Service credentials and library data
//! are not part of the desktop preference document.
use super::Preferences;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};
const LIMIT: u64 = 64 * 1024;
#[derive(Serialize, Deserialize)]
struct Backup {
    format: String,
    version: u32,
    preferences: Preferences,
}
pub fn load(path: &Path) -> Result<Preferences> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    decode(&bytes)
}
fn decode(bytes: &[u8]) -> Result<Preferences> {
    ensure!(bytes.len() as u64 <= LIMIT, "备份文件超过 64 KiB 限制");
    let mut backup: Backup = serde_json::from_slice(bytes).context("无法识别备份文件")?;
    ensure!(
        backup.format == "splayer-gpui-preferences" && backup.version == 1,
        "不支持的备份格式或版本"
    );
    backup.preferences.normalize();
    Ok(backup.preferences)
}
pub fn save(path: &Path, preferences: Preferences) -> Result<()> {
    crate::json_store::write(
        path,
        &Backup {
            format: "splayer-gpui-preferences".into(),
            version: 1,
            preferences,
        },
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spectrum_preferences_default_safely_and_survive_normalized_backup_round_trip() {
        let legacy =
            decode(br#"{"format":"splayer-gpui-preferences","version":1,"preferences":{}}"#)
                .unwrap();
        assert!(!legacy.spectrum_enabled);
        assert_eq!(legacy.spectrum_bar_width, 4);
        assert!(!legacy.spectrum_reverse);

        for (width, expected) in [(0, 1), (4, 4), (255, 12)] {
            let document = serde_json::json!({
                "format": "splayer-gpui-preferences",
                "version": 1,
                "preferences": {
                    "spectrum_enabled": true,
                    "spectrum_bar_width": width,
                    "spectrum_reverse": true,
                    "reduce_motion": true,
                }
            });
            let restored = decode(&serde_json::to_vec(&document).unwrap()).unwrap();
            assert_eq!(restored.spectrum_bar_width, expected);
            let round_trip = decode(
                &serde_json::to_vec(&Backup {
                    format: "splayer-gpui-preferences".into(),
                    version: 1,
                    preferences: restored,
                })
                .unwrap(),
            )
            .unwrap();
            assert!(round_trip.spectrum_enabled);
            assert_eq!(round_trip.spectrum_bar_width, expected);
            assert!(round_trip.spectrum_reverse);
            assert!(round_trip.reduce_motion);
        }
    }

    #[test]
    fn reject_unrelated_oversized_and_future_documents() {
        assert!(decode(br#"{}"#).is_err());
        assert!(
            decode(br#"{"format":"splayer-gpui-preferences","version":2,"preferences":{}}"#)
                .is_err()
        );
        assert!(decode(&vec![b' '; LIMIT as usize + 1]).is_err());
        let input = br#"{"format":"splayer-gpui-preferences","version":1,"preferences":{"cover_ratio":20,"remember_window_state":false}}"#;
        let restored = decode(input).unwrap();
        assert_eq!(restored.cover_ratio, 0.6);
        assert!(!restored.remember_window_state);
    }
}
