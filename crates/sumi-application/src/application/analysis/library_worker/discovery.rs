//! Enumerate supported physical media and defer CUE sheets until media commits finish.
use super::{AnalysisCancelToken, AppError};
use std::path::PathBuf;

const LOCAL_SCAN_MAX_CUE_FILES: usize = 4096;

pub(super) fn discover(
    root_path: &str,
    cancel_token: &AnalysisCancelToken,
    mut visit_media: impl FnMut(PathBuf) -> Result<(), AppError>,
) -> Result<Vec<PathBuf>, AppError> {
    let mut cue_paths = Vec::new();
    // A scan-scoped pool: the default walks on the global rayon pool, which
    // leaves one idle thread per core alive for the rest of the process.
    let walker = jwalk::WalkDir::new(root_path)
        .skip_hidden(true)
        .parallelism(jwalk::Parallelism::RayonNewPool(2));
    for entry in walker {
        cancel_token.check()?;
        let entry = entry.map_err(|e| {
            AppError::Failed(format!(
                "Failed to walk local library '{}': {}",
                root_path, e
            ))
        })?;
        let path = entry.path();
        let file_type = entry.file_type();
        if file_type.is_symlink() {
            log::warn!(
                "Skipping symlink during local library scan: '{}'",
                path.display()
            );
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        if path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("cue"))
        {
            if cue_paths.len() == LOCAL_SCAN_MAX_CUE_FILES {
                return Err(AppError::Failed(format!(
                    "Local library scan contains more than {LOCAL_SCAN_MAX_CUE_FILES} CUE files"
                )));
            }
            cue_paths.push(path);
        } else if is_supported_media_path(&path) {
            visit_media(path)?;
        }
    }
    Ok(cue_paths)
}

pub(crate) fn is_supported_media_path(path: &std::path::Path) -> bool {
    const SUPPORTED_EXTENSIONS: &[&str] = &[
        "mp3", "flac", "wav", "aac", "m4a", "ogg", "opus", "wma", "ape", "wv", "alac", "aiff",
        "aif", "dsf", "dff", "mpc", "tak", "tta", "ac3", "dts", "thd", "truehd", "mka", "mkv",
        "mp4", "m4v", "mov", "webm", "asf", "amr", "au", "ra", "rm", "3gp",
    ];

    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            SUPPORTED_EXTENSIONS
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        })
        .unwrap_or(false)
}
