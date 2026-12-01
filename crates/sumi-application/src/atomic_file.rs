//! Durable same-directory file publication shared by settings, caches and metadata.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn write(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let temp_path = unique_temp_path(path, parent);
    let write_result = (|| -> Result<(), String> {
        let mut temp = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp_path)
            .map_err(|e| {
                format!(
                    "Failed to create temporary file '{}': {}",
                    temp_path.display(),
                    e
                )
            })?;
        temp.write_all(content).map_err(|e| {
            format!(
                "Failed to write temporary file '{}': {}",
                temp_path.display(),
                e
            )
        })?;
        temp.sync_all().map_err(|e| {
            format!(
                "Failed to flush temporary file '{}': {}",
                temp_path.display(),
                e
            )
        })?;
        drop(temp);
        replace(&temp_path, path).map_err(|e| {
            format!(
                "Failed to replace file '{}' with '{}': {}",
                path.display(),
                temp_path.display(),
                e
            )
        })?;
        Ok(())
    })();

    if write_result.is_err() {
        if let Err(error) = fs::remove_file(&temp_path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "Failed to remove temporary file '{}': {error}",
                    temp_path.display()
                );
            }
        }
    }
    write_result
}

fn unique_temp_path(path: &Path, parent: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("data");
    let nonce = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".{}.{}.{}.tmp",
        file_name,
        std::process::id(),
        nonce
    ))
}

#[cfg(not(windows))]
pub(crate) fn replace(temp_path: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(temp_path, destination)
}

#[cfg(windows)]
pub(crate) fn replace(temp_path: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        REPLACEFILE_WRITE_THROUGH,
    };

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    let replacement = wide(temp_path);
    let target = wide(destination);
    // SAFETY: both paths are valid, null-terminated UTF-16 buffers kept alive
    // throughout the call; optional backup and reserved parameters are null.
    let succeeded = unsafe {
        if destination.exists() {
            ReplaceFileW(
                target.as_ptr(),
                replacement.as_ptr(),
                std::ptr::null(),
                REPLACEFILE_WRITE_THROUGH,
                std::ptr::null(),
                std::ptr::null(),
            )
        } else {
            MoveFileExW(
                replacement.as_ptr(),
                target.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
    };

    if succeeded == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}
