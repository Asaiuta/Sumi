use super::super::library::{finalize_scan, persist_library_scan_task};
use super::super::AnalysisCancelToken;
use super::{LOCAL_SCAN_DB_BATCH_SIZE, LOCAL_SCAN_PROGRESS_INTERVAL};
use crate::application::{state::AppState, state_view::record_webdav_probe};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) fn is_supported_media_href(path: &str) -> bool {
    const SUPPORTED_EXTENSIONS: &[&str] = &[
        "flac", "mp3", "wav", "m4a", "aac", "ogg", "opus", "aiff", "aif", "wma", "alac",
    ];

    let trimmed = path.split('?').next().unwrap_or(path).trim_end_matches('/');
    let ext = trimmed.rsplit('.').next().unwrap_or("");
    SUPPORTED_EXTENSIONS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(ext))
}

pub(in crate::application::analysis) fn scan_webdav_library(
    data: &Arc<AppState>,
    scan_task_id: u64,
    _started_at: u64,
    root_id: i64,
    root_path: &str,
    source_key: &str,
    cancel_token: AnalysisCancelToken,
) -> Result<(), String> {
    cancel_token.check()?;
    data.app_db
        .begin_library_scan_seen_set(scan_task_id)
        .map_err(|e| format!("Failed to prepare WebDAV library scan seen set: {}", e))?;
    let snapshot = data
        .app_db
        .load_library_scan_snapshot(root_id)
        .map_err(|e| format!("Failed to load WebDAV library scan snapshot: {}", e))?;
    let webdav_cfg = data
        .app_db
        .load_webdav_source_config(source_key)?
        .map(|source| source.config)
        .ok_or_else(|| format!("WebDAV source '{}' not found", source_key))?;

    if !webdav_cfg.is_configured() {
        return Err("WebDAV source is not configured".to_string());
    }

    let source_access = crate::player::MediaSourceAccess::trusted_origin(
        &webdav_cfg
            .normalized_origin()
            .map_err(|error| format!("Invalid WebDAV source '{}': {}", source_key, error))?,
        webdav_cfg.http_credentials(),
    )?;
    let mut scanned = 0_u64;
    let mut indexed = 0_u64;
    let mut failed_count = 0_u64;
    let mut first_failure = None;
    let mut seen_media_ids = Vec::with_capacity(LOCAL_SCAN_DB_BATCH_SIZE);
    let traversal = traverse_webdav_tree(
        root_path,
        &cancel_token,
        WEBDAV_SCAN_LIMITS,
        |path| {
            let browse_started_at = Instant::now();
            let entries = webdav_cfg.list(path).map_err(|e| {
                record_webdav_probe(data.as_ref(), browse_started_at.elapsed(), false);
                format!("Failed to browse WebDAV path '{}': {}", path, e)
            })?;
            record_webdav_probe(data.as_ref(), browse_started_at.elapsed(), true);
            Ok(entries)
        },
        |entry| {
            cancel_token.check()?;
            if !is_supported_media_href(&entry.url) {
                return Ok(());
            }

            scanned += 1;
            cancel_token.check()?;
            match crate::decoder::StreamingDecoder::open_with_credentials_and_cancel(
                source_access.media_location(&entry.url)?,
                source_access.credentials(),
                Some(cancel_token.decode_token()),
            ) {
                Ok(decoder) => {
                    let info = decoder.info().clone();
                    let _commit = cancel_token.commit()?;
                    match data.app_db.record_media_metadata(
                        &entry.url,
                        &info.metadata,
                        info.duration_secs,
                        Some(info.sample_rate),
                        Some(info.channels),
                    ) {
                        Ok(media_id) => {
                            indexed += 1;
                            seen_media_ids.push(media_id);
                        }
                        Err(e) => {
                            log::warn!("Failed to index remote media '{}': {}", entry.url, e);
                            failed_count += 1;
                            first_failure.get_or_insert_with(|| format!("{} ({})", entry.url, e));
                        }
                    }
                }
                Err(e) => {
                    if let Some(existing) = snapshot.get(&entry.url) {
                        seen_media_ids.push(existing.media_id.clone());
                    }
                    failed_count += 1;
                    first_failure.get_or_insert_with(|| format!("{} ({})", entry.url, e));
                    log::warn!("Skipping remote media '{}': {}", entry.url, e);
                }
            }

            if seen_media_ids.len() >= LOCAL_SCAN_DB_BATCH_SIZE {
                let _commit = cancel_token.commit()?;
                data.app_db
                    .mark_library_scan_seen_media_ids(scan_task_id, &seen_media_ids)?;
                seen_media_ids.clear();
            }
            if scanned.is_multiple_of(LOCAL_SCAN_PROGRESS_INTERVAL) {
                // Progress is advisory; finalization and the scheduler own terminal task/catalog publication.
                persist_library_scan_task(data, scan_task_id, scanned, indexed);
            }
            Ok(())
        },
    )?;
    if let Some(reason) = traversal.partial_reason.as_deref() {
        log::warn!(
            "WebDAV library scan for root {} finished partially: {}",
            root_id,
            reason
        );
    }

    let partial_reason = traversal.partial_reason.or_else(|| {
        first_failure
            .map(|failure| format!("{failed_count} remote file(s) could not be indexed: {failure}"))
    });
    {
        let _commit = cancel_token.commit()?;
        data.app_db
            .mark_library_scan_seen_media_ids(scan_task_id, &seen_media_ids)
            .map_err(|e| format!("Failed to persist WebDAV library scan seen set: {}", e))?;
    }
    finalize_scan(
        data,
        root_id,
        scan_task_id,
        &cancel_token,
        partial_reason,
        scanned,
    )?;
    Ok(())
}

fn traverse_webdav_tree<ListDirectory, VisitFile>(
    root_path: &str,
    cancel_token: &AnalysisCancelToken,
    limits: WebDavTraversalLimits,
    mut list_directory: ListDirectory,
    mut visit_file: VisitFile,
) -> Result<WebDavTraversalResult, String>
where
    ListDirectory: FnMut(&str) -> Result<Vec<crate::webdav::DavEntry>, String>,
    VisitFile: FnMut(crate::webdav::DavEntry) -> Result<(), String>,
{
    let started_at = Instant::now();
    let mut result = WebDavTraversalResult::default();
    let mut visited = HashMap::new();
    let root_visit_path = normalize_webdav_visit_path(root_path);
    visited.insert(root_visit_path.to_ascii_lowercase(), root_visit_path);
    let mut stack = vec![(root_path.to_string(), 0_usize)];

    'walk: while let Some((path, depth)) = stack.pop() {
        cancel_token.check()?;
        if started_at.elapsed() >= limits.max_duration {
            result.partial_reason = Some(limits.time_limit_reason());
            break;
        }

        let entries = list_directory(&path)?;
        if started_at.elapsed() >= limits.max_duration {
            result.partial_reason = Some(limits.time_limit_reason());
            break;
        }

        for entry in entries {
            cancel_token.check()?;
            if started_at.elapsed() >= limits.max_duration {
                result.partial_reason = Some(limits.time_limit_reason());
                break 'walk;
            }
            if result.listed_entries >= limits.max_listed_entries {
                result.partial_reason = Some(format!(
                    "WebDAV scan reached listing entry limit of {}",
                    limits.max_listed_entries
                ));
                break 'walk;
            }
            result.listed_entries += 1;

            if entry.is_dir {
                if entry.href.is_empty() {
                    continue;
                }
                let child_depth = depth.saturating_add(1);
                if child_depth > limits.max_depth {
                    result.partial_reason.get_or_insert_with(|| {
                        format!("WebDAV scan reached maximum depth of {}", limits.max_depth)
                    });
                    continue;
                }
                let child_visit_path = normalize_webdav_visit_path(&entry.href);
                let child_visit_key = child_visit_path.to_ascii_lowercase();
                match visited.get(&child_visit_key) {
                    None => {
                        visited.insert(child_visit_key, child_visit_path);
                        stack.push((entry.href, child_depth));
                    }
                    Some(existing_path) if existing_path != &child_visit_path => {
                        result.partial_reason.get_or_insert_with(|| {
                            "WebDAV scan skipped paths that differ only by ASCII case".to_string()
                        });
                    }
                    Some(_) => {}
                }
                continue;
            }

            visit_file(entry)?;
            if started_at.elapsed() >= limits.max_duration {
                result.partial_reason = Some(limits.time_limit_reason());
                break 'walk;
            }
        }
    }

    Ok(result)
}

#[cfg(test)]
fn normalize_webdav_visit_key(href: &str) -> String {
    normalize_webdav_visit_path(href).to_ascii_lowercase()
}

fn normalize_webdav_visit_path(href: &str) -> String {
    let trimmed = href.trim();
    let path = reqwest::Url::parse(trimmed)
        .ok()
        .filter(|url| url.has_host())
        .map(|url| url.path().to_string())
        .unwrap_or_else(|| trimmed.split(['?', '#']).next().unwrap_or("").to_string());
    let decoded = percent_encoding::percent_decode_str(&path).decode_utf8_lossy();
    let normalized_separators = decoded.replace('\\', "/");
    let mut segments = Vec::new();
    for segment in normalized_separators.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            value => segments.push(value.to_string()),
        }
    }

    if segments.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", segments.join("/"))
    }
}

const WEBDAV_SCAN_LIMITS: WebDavTraversalLimits = WebDavTraversalLimits {
    max_depth: 64,
    max_listed_entries: 100_000,
    max_duration: Duration::from_secs(60 * 60),
};

#[derive(Clone, Copy)]
struct WebDavTraversalLimits {
    max_depth: usize,
    max_listed_entries: u64,
    max_duration: Duration,
}

impl WebDavTraversalLimits {
    fn time_limit_reason(self) -> String {
        format!(
            "WebDAV scan reached time limit of {} seconds",
            self.max_duration.as_secs()
        )
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
struct WebDavTraversalResult {
    listed_entries: u64,
    partial_reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::{
        normalize_webdav_visit_key, traverse_webdav_tree, AnalysisCancelToken,
        WebDavTraversalLimits,
    };
    use crate::webdav::DavEntry;
    use std::time::Duration;

    #[test]
    fn webdav_traversal_reports_depth_entry_and_time_bounds() {
        let cancel_token = AnalysisCancelToken::new();
        let depth_result = traverse_webdav_tree(
            "/",
            &cancel_token,
            WebDavTraversalLimits {
                max_depth: 1,
                max_listed_entries: 100,
                max_duration: Duration::from_secs(60),
            },
            |path| match normalize_webdav_visit_key(path).as_str() {
                "/" => Ok(vec![dav_entry("/a", true)]),
                "/a" => Ok(vec![dav_entry("/a/b", true)]),
                _ => panic!("depth-limited child must not be listed"),
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(depth_result
            .partial_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("maximum depth")));

        let mut visited_files = 0;
        let entry_result = traverse_webdav_tree(
            "/",
            &cancel_token,
            WebDavTraversalLimits {
                max_depth: 8,
                max_listed_entries: 2,
                max_duration: Duration::from_secs(60),
            },
            |_| {
                Ok(vec![
                    dav_entry("/a.flac", false),
                    dav_entry("/b.flac", false),
                    dav_entry("/c.flac", false),
                ])
            },
            |_| {
                visited_files += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(visited_files, 2);
        assert!(entry_result
            .partial_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("entry limit")));

        let time_result = traverse_webdav_tree(
            "/",
            &cancel_token,
            WebDavTraversalLimits {
                max_depth: 8,
                max_listed_entries: 100,
                max_duration: Duration::ZERO,
            },
            |_| panic!("expired traversal must not list a directory"),
            |_| Ok(()),
        )
        .unwrap();
        assert!(time_result
            .partial_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("time limit")));
    }

    #[test]
    fn webdav_traversal_terminates_normalized_alias_cycle() {
        let cancel_token = AnalysisCancelToken::new();
        let limits = WebDavTraversalLimits {
            max_depth: 8,
            max_listed_entries: 100,
            max_duration: Duration::from_secs(60),
        };
        let mut listed_paths = Vec::new();
        let result = traverse_webdav_tree(
            "/",
            &cancel_token,
            limits,
            |path| {
                listed_paths.push(path.to_string());
                if normalize_webdav_visit_key(path) == "/" {
                    Ok(vec![
                        dav_entry("/A/", true),
                        dav_entry("/%61", true),
                        dav_entry("/a", true),
                        dav_entry("https://nas.example.test/a/?token=1", true),
                    ])
                } else {
                    Ok(vec![dav_entry("/", true)])
                }
            },
            |_| Ok(()),
        )
        .unwrap();

        assert_eq!(listed_paths, vec!["/".to_string(), "/A/".to_string()]);
        assert_eq!(result.listed_entries, 5);
        assert!(result
            .partial_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("ASCII case")));
    }

    #[test]
    fn webdav_visit_key_normalizes_url_encoding_case_and_path_shape() {
        let expected = "/dav/music/a";
        for href in [
            "/DAV/music/%61/",
            "https://nas.example.test/dav/music/A?token=1#fragment",
            r"\dav\music\.\a",
            "/dav/music/child/../a",
        ] {
            assert_eq!(normalize_webdav_visit_key(href), expected);
        }
        assert_eq!(normalize_webdav_visit_key("/dav/%2e%2e/music"), "/music");
    }

    fn dav_entry(href: &str, is_dir: bool) -> DavEntry {
        DavEntry {
            href: href.to_string(),
            display_name: href.to_string(),
            is_dir,
            content_length: None,
            content_type: None,
            url: href.to_string(),
        }
    }
}
