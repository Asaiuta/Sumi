use super::LibraryService;
use crate::app_database::{LibraryCleanupReport, LibraryRootRecord, LibraryRootSourceKind};
use crate::application::{AppError, changes::Domain, jobs::Ticket};
use crate::source_policy::looks_like_http_url as is_http_url;
use std::path::{Path, PathBuf};

pub struct DeletedFile {
    pub media_id: String,
    pub source_path: String,
    pub cleanup: LibraryCleanupReport,
}

impl LibraryService {
    pub fn delete_media(&self, ids: Vec<String>) -> Result<Ticket<LibraryCleanupReport>, AppError> {
        if ids.is_empty() {
            return Err(AppError::InvalidInput("media_ids cannot be empty".into()));
        }
        self.mutate(
            &[
                Domain::Catalog,
                Domain::Playlists,
                Domain::Likes,
                Domain::History,
                Domain::Listening,
                Domain::Queue,
                Domain::Analysis,
            ],
            move |state| {
                let cleanup = state
                    .app_db
                    .delete_media_items_with_cleanup_report(&ids)
                    .map_err(AppError::Database)?;
                crate::application::playback::queue_order::reconcile_runtime_after_library_cleanup(
                    state, &cleanup,
                );
                Ok(cleanup)
            },
        )
    }
    pub fn delete_file(&self, media_id: String) -> Result<Ticket<DeletedFile>, AppError> {
        if media_id.trim().is_empty() {
            return Err(AppError::InvalidInput("media_id cannot be empty".into()));
        }
        let state = self.0.state()?;
        let owned = state.clone();
        state.online.jobs.spawn_drain(async move {
            let prepare = owned.clone();
            let item = owned.db_jobs.spawn_blocking(move |closing| {
                closing.check()?;
                let item = prepare.app_db.media_metadata_for_path(media_id.trim()).map_err(AppError::Database)?
                    .ok_or_else(|| AppError::NotFound("Media item not found".into()))?;
                if item.source_kind != "local" { return Err(AppError::InvalidInput("Only local library files can be deleted from disk".into())); }
                let roots = prepare.app_db.list_library_roots().map_err(AppError::Database)?;
                let target = resolve_local_library_delete_target(&item.source_path, &roots).map_err(AppError::InvalidInput)?;
                std::fs::remove_file(&target).map_err(|e| AppError::Failed(format!("Failed to delete local media file '{}': {e}", target.display())))?;
                Ok(item)
            })?.result().await?;
            // Once the file has been removed, persist cleanup even during close.
            let commit = owned.clone();
            owned.control.submit_wait(move || {
                let cleanup = commit
                    .app_db
                    .delete_media_items_with_cleanup_report(std::slice::from_ref(&item.media_id))
                    .map_err(AppError::Database)?;
                crate::application::playback::queue_order::reconcile_runtime_after_library_cleanup(&commit, &cleanup);
                commit.changes.publish(&[Domain::Catalog, Domain::Playlists, Domain::Likes, Domain::History, Domain::Listening, Domain::Queue, Domain::Analysis]);
                Ok(DeletedFile { media_id: item.media_id, source_path: item.source_path, cleanup })
            }).await?.result().await
        })
    }
}

pub(crate) fn resolve_local_library_delete_target(
    source_path: &str,
    roots: &[LibraryRootRecord],
) -> Result<PathBuf, String> {
    let trimmed = source_path.trim();
    if trimmed.is_empty() {
        return Err("Cannot delete an empty path".to_string());
    }
    if is_http_url(trimmed) {
        return Err("Only local files can be deleted from disk".to_string());
    }

    let target = PathBuf::from(trimmed);
    if !target.is_absolute() {
        return Err("Refusing to delete a relative path".to_string());
    }
    if is_windows_unc_path(&target) {
        return Err("Refusing to delete a UNC path".to_string());
    }

    let target_meta = std::fs::symlink_metadata(&target).map_err(|e| {
        format!(
            "Failed to inspect delete target '{}': {}",
            target.display(),
            e
        )
    })?;
    let target_type = target_meta.file_type();
    if target_type.is_symlink() {
        return Err("Refusing to delete symbolic links".to_string());
    }
    if !target_type.is_file() {
        return Err(format!(
            "Refusing to delete a path that is not a regular file: {}",
            target.display()
        ));
    }

    let canonical_target = target.canonicalize().map_err(|e| {
        format!(
            "Failed to resolve delete target '{}': {}",
            target.display(),
            e
        )
    })?;
    if is_windows_system_path(&canonical_target) {
        return Err("Refusing to delete files from Windows system directories".to_string());
    }

    for root in roots
        .iter()
        .filter(|root| root.source_kind == LibraryRootSourceKind::Local)
    {
        let root_path_value = root.source_path.trim();
        if root_path_value.is_empty() || is_http_url(root_path_value) {
            continue;
        }

        let root_path = PathBuf::from(root_path_value);
        if !root_path.is_absolute() || is_windows_unc_path(&root_path) {
            continue;
        }

        let Ok(root_meta) = std::fs::symlink_metadata(&root_path) else {
            continue;
        };
        let root_type = root_meta.file_type();
        if root_type.is_symlink() || !root_type.is_dir() {
            continue;
        }

        let Ok(canonical_root) = root_path.canonicalize() else {
            continue;
        };
        if is_broad_filesystem_root(&canonical_root) || is_windows_system_path(&canonical_root) {
            continue;
        }
        if canonical_target.starts_with(&canonical_root) {
            return Ok(canonical_target);
        }
    }

    Err("Refusing to delete a file outside configured local library roots".to_string())
}

fn is_broad_filesystem_root(path: &Path) -> bool {
    path.parent().is_none()
}

#[cfg(windows)]
fn is_windows_unc_path(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix))
            if matches!(
                prefix.kind(),
                std::path::Prefix::UNC(_, _) | std::path::Prefix::VerbatimUNC(_, _)
            )
    )
}

#[cfg(not(windows))]
fn is_windows_unc_path(_path: &Path) -> bool {
    false
}

#[cfg(windows)]
fn is_windows_system_path(path: &Path) -> bool {
    [
        "SystemRoot",
        "WINDIR",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ]
    .into_iter()
    .filter_map(std::env::var_os)
    .map(PathBuf::from)
    .filter(|candidate| !candidate.as_os_str().is_empty())
    .any(|candidate| {
        let canonical = candidate.canonicalize().unwrap_or(candidate);
        path.starts_with(canonical)
    })
}

#[cfg(not(windows))]
fn is_windows_system_path(_path: &Path) -> bool {
    false
}

#[cfg(test)]
use crate::application::{
    analysis::library_root::{LibraryScanRoot, classify_library_scan_root},
    queue::library::media_ids_with_start,
};
#[cfg(test)]
mod tests {
    use super::{
        LibraryScanRoot, classify_library_scan_root, media_ids_with_start,
        resolve_local_library_delete_target,
    };
    use crate::app_database::{LibraryRootRecord, LibraryRootScanStatus, LibraryRootSourceKind};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempCase {
        path: PathBuf,
    }

    impl TempCase {
        fn new(name: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "audio-player-delete-file-{name}-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempCase {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn root_record(path: &Path, source_kind: LibraryRootSourceKind) -> LibraryRootRecord {
        LibraryRootRecord {
            root_id: 1,
            source_key: None,
            source_path: path.to_string_lossy().to_string(),
            source_kind,
            display_name: "Library".to_string(),
            scan_status: LibraryRootScanStatus::Completed,
            track_count: 1,
            last_scan_started_at_epoch_secs: None,
            last_scan_finished_at_epoch_secs: None,
            updated_at_epoch_secs: 0,
            cue_encoding: "auto".into(),
        }
    }

    #[test]
    fn media_ids_with_start_keeps_submitted_order_when_start_exists() {
        let ids = media_ids_with_start(
            &["a".to_string(), "b".to_string(), "c".to_string()],
            Some("b"),
        );

        assert_eq!(ids, vec!["a".to_string(), "b".to_string(), "c".to_string()]);
    }

    #[test]
    fn media_ids_with_start_prepends_missing_start_media() {
        let ids = media_ids_with_start(
            &["a".to_string(), "b".to_string(), "c".to_string()],
            Some("z"),
        );

        assert_eq!(
            ids,
            vec![
                "z".to_string(),
                "a".to_string(),
                "b".to_string(),
                "c".to_string()
            ]
        );
    }

    #[test]
    fn media_ids_with_start_leaves_ids_without_start_media() {
        let ids = media_ids_with_start(&["a".to_string(), "b".to_string(), "c".to_string()], None);

        assert_eq!(ids, vec!["a".to_string(), "b".to_string(), "c".to_string()]);
    }

    #[test]
    fn library_scan_root_requires_source_identity_for_remote_inputs() {
        let webdav = classify_library_scan_root(" /music ", Some(" archive "), true, |_| {
            panic!("WebDAV roots must not use local path validation")
        })
        .unwrap();
        assert_eq!(
            webdav,
            LibraryScanRoot::WebDav {
                path: "/music".to_string(),
                source_key: "archive".to_string(),
            }
        );

        for path in ["http://127.0.0.1/music", "HTTPS://example.test/music"] {
            let error = classify_library_scan_root(path, None, true, |value| Ok(value.to_string()))
                .unwrap_err();
            assert!(error.contains("configured WebDAV source"));
        }

        assert!(
            classify_library_scan_root("/music", Some("archive"), true, |value| {
                Ok(value.to_string())
            })
            .is_ok()
        );
        assert!(
            classify_library_scan_root(
                "https://example.test/music",
                Some("archive"),
                true,
                |value| Ok(value.to_string()),
            )
            .is_err()
        );
    }

    #[test]
    fn library_scan_root_keeps_platform_specific_local_path_semantics() {
        let windows_error =
            classify_library_scan_root("/music", None, true, |value| Ok(value.to_string()))
                .unwrap_err();
        assert!(windows_error.contains("on Windows"));

        let unix_root = classify_library_scan_root("/music", None, false, |value| {
            Ok(format!("validated:{value}"))
        })
        .unwrap();
        assert_eq!(
            unix_root,
            LibraryScanRoot::Local {
                path: "validated:/music".to_string(),
            }
        );
    }

    #[test]
    fn delete_target_allows_regular_file_inside_local_library_root() {
        let temp = TempCase::new("inside");
        let library_root = temp.path.join("library");
        let album_dir = library_root.join("album");
        fs::create_dir_all(&album_dir).unwrap();
        let track_path = album_dir.join("track.flac");
        fs::write(&track_path, b"audio").unwrap();

        let resolved = resolve_local_library_delete_target(
            &track_path.to_string_lossy(),
            &[root_record(&library_root, LibraryRootSourceKind::Local)],
        )
        .unwrap();

        assert_eq!(resolved, track_path.canonicalize().unwrap());
    }

    #[test]
    fn delete_target_rejects_file_outside_local_library_roots() {
        let temp = TempCase::new("outside");
        let library_root = temp.path.join("library");
        let outside_dir = temp.path.join("outside");
        fs::create_dir_all(&library_root).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        let outside_track = outside_dir.join("track.flac");
        fs::write(&outside_track, b"audio").unwrap();

        let error = resolve_local_library_delete_target(
            &outside_track.to_string_lossy(),
            &[root_record(&library_root, LibraryRootSourceKind::Local)],
        )
        .unwrap_err();

        assert!(error.contains("outside configured local library roots"));
    }

    #[test]
    fn delete_target_rejects_directories() {
        let temp = TempCase::new("directory");
        let library_root = temp.path.join("library");
        let album_dir = library_root.join("album");
        fs::create_dir_all(&album_dir).unwrap();

        let error = resolve_local_library_delete_target(
            &album_dir.to_string_lossy(),
            &[root_record(&library_root, LibraryRootSourceKind::Local)],
        )
        .unwrap_err();

        assert!(error.contains("not a regular file"));
    }

    #[test]
    fn delete_target_rejects_remote_urls() {
        let temp = TempCase::new("remote");
        let library_root = temp.path.join("library");
        fs::create_dir_all(&library_root).unwrap();

        let error = resolve_local_library_delete_target(
            "https://example.test/music/track.flac",
            &[root_record(&library_root, LibraryRootSourceKind::Local)],
        )
        .unwrap_err();

        assert!(error.contains("Only local files"));
    }

    #[test]
    fn delete_target_ignores_non_local_library_roots() {
        let temp = TempCase::new("non-local-root");
        let library_root = temp.path.join("library");
        fs::create_dir_all(&library_root).unwrap();
        let track_path = library_root.join("track.flac");
        fs::write(&track_path, b"audio").unwrap();

        let error = resolve_local_library_delete_target(
            &track_path.to_string_lossy(),
            &[root_record(&library_root, LibraryRootSourceKind::WebDav)],
        )
        .unwrap_err();

        assert!(error.contains("outside configured local library roots"));
    }

    #[cfg(unix)]
    #[test]
    fn delete_target_rejects_symbolic_links() {
        use std::os::unix::fs::symlink;

        let temp = TempCase::new("symlink");
        let library_root = temp.path.join("library");
        fs::create_dir_all(&library_root).unwrap();
        let real_track = library_root.join("track.flac");
        let link_track = library_root.join("link.flac");
        fs::write(&real_track, b"audio").unwrap();
        symlink(&real_track, &link_track).unwrap();

        let error = resolve_local_library_delete_target(
            &link_track.to_string_lossy(),
            &[root_record(&library_root, LibraryRootSourceKind::Local)],
        )
        .unwrap_err();

        assert!(error.contains("symbolic links"));
    }
}
