//! Prepare CUE sheets and missing physical metadata without publishing catalog changes.
use super::{AnalysisCancelToken, AppError};
use crate::app_database::AppDatabase;
use std::path::{Path, PathBuf};

pub(super) struct CueScan {
    pub(super) sheet: crate::cue_sheet::CueSheet,
    pub(super) versions: Vec<CueFileVersion>,
    pub(super) audio: Vec<CueAudio>,
}

pub(super) struct CueAudio {
    pub(super) path: String,
    pub(super) metadata: crate::metadata::LocalMetadata,
    pub(super) codec: Option<String>,
    pub(super) version: CueFileVersion,
}

pub(super) fn prepare(
    database: &AppDatabase,
    root: &Path,
    cue_path: &Path,
    encoding: crate::cue_sheet::CueTextEncoding,
    cancel_token: &AnalysisCancelToken,
) -> Result<CueScan, AppError> {
    cancel_token.check()?;
    let sheet = crate::cue_sheet::parse_file(
        cue_path,
        std::slice::from_ref(&root.to_path_buf()),
        encoding,
    )
    .map_err(|error| {
        AppError::Failed(format!(
            "Failed to parse CUE '{}': {error}",
            cue_path.display()
        ))
    })?;

    let versions = sheet
        .files
        .iter()
        .map(|file| CueFileVersion::read(&file.path))
        .collect::<Result<Vec<_>, _>>()
        .map_err(AppError::Failed)?;
    let mut probed_files = Vec::new();
    let mut probed_paths = std::collections::HashSet::new();
    for (file, version) in sheet.files.iter().zip(&versions) {
        cancel_token.check()?;
        let path = file.path.to_string_lossy().into_owned();
        let media_id = crate::app_database::media_id_for_path(&path);
        if !probed_paths.insert(media_id) {
            continue;
        }
        let current = database.media_metadata_for_path(&path)?;
        if current
            .as_ref()
            .is_some_and(|record| record.sample_rate.is_some() && record.duration_secs.is_some())
        {
            continue;
        }
        let mut local = crate::metadata::read_local_metadata(&path).map_err(AppError::Failed)?;
        local.metadata.cover_art = None;
        version.validate().map_err(AppError::Failed)?;
        let codec = crate::metadata::read_local_codec(&path);
        probed_files.push(CueAudio {
            path,
            metadata: local,
            codec,
            version: version.clone(),
        });
    }

    Ok(CueScan {
        sheet,
        versions,
        audio: probed_files,
    })
}

#[derive(Clone)]
pub(super) struct CueFileVersion {
    path: PathBuf,
    pub(super) size: u64,
    modified: std::time::SystemTime,
    created_at_epoch_secs: Option<f64>,
}

impl CueFileVersion {
    pub(super) fn read(path: &Path) -> Result<Self, String> {
        let metadata = std::fs::metadata(path).map_err(|error| {
            format!(
                "Failed to inspect CUE audio file '{}': {error}",
                path.display()
            )
        })?;
        let modified = metadata.modified().map_err(|error| {
            format!(
                "Failed to read CUE audio modification time '{}': {error}",
                path.display()
            )
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            size: metadata.len(),
            modified,
            created_at_epoch_secs: metadata
                .created()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs_f64()),
        })
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        let current = Self::read(&self.path)?;
        if current.size != self.size || current.modified != self.modified {
            return Err(format!(
                "CUE audio file changed while it was being indexed: {}",
                self.path.display()
            ));
        }
        Ok(())
    }

    pub(super) fn modified_epoch_millis(&self) -> Result<f64, String> {
        self.modified
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as f64)
            .map_err(|error| {
                format!("CUE audio modification time predates the Unix epoch: {error}")
            })
    }

    pub(super) fn created_epoch_secs(&self) -> Option<f64> {
        self.created_at_epoch_secs
    }
}
