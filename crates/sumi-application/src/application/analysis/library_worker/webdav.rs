use super::super::AnalysisCancelToken;
use super::super::library::{finalize_scan, persist_library_scan_task};
use super::{LOCAL_SCAN_DB_BATCH_SIZE, LOCAL_SCAN_PROGRESS_INTERVAL};
use crate::application::{AppError, state::AppState};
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
) -> Result<(), AppError> {
    cancel_token.check()?;
    data.app_db
        .begin_library_scan_seen_set(scan_task_id)
        .map_err(|e| {
            AppError::Failed(format!(
                "Failed to prepare WebDAV library scan seen set: {}",
                e
            ))
        })?;
    let snapshot = data
        .app_db
        .load_library_scan_snapshot(root_id)
        .map_err(|e| {
            AppError::Failed(format!(
                "Failed to load WebDAV library scan snapshot: {}",
                e
            ))
        })?;
    let webdav_cfg = data
        .app_db
        .load_webdav_source_config(source_key)
        .map_err(AppError::Database)?
        .map(|source| source.config)
        .ok_or_else(|| AppError::NotFound(format!("WebDAV source '{}' not found", source_key)))?;

    if !webdav_cfg.is_configured() {
        return Err(AppError::InvalidInput(
            "WebDAV source is not configured".into(),
        ));
    }

    let source_access = crate::player::MediaSourceAccess::trusted_origin(
        &webdav_cfg.normalized_origin().map_err(|error| {
            AppError::Failed(format!("Invalid WebDAV source '{}': {}", source_key, error))
        })?,
        webdav_cfg.http_credentials(),
    )
    .map_err(AppError::Failed)?;
    let mut scanned = 0_u64;
    let mut batch = WebDavScanBatch::new();
    let traversal = match traverse_webdav_tree(
        root_path,
        &cancel_token,
        WEBDAV_SCAN_LIMITS,
        |path, remaining_entries| {
            let browse_started_at = Instant::now();
            let listing = webdav_cfg
                .list_for_scan(path, remaining_entries as usize)
                .map_err(|e| {
                    data.webdav.record_probe(browse_started_at.elapsed(), false);
                    AppError::Failed(format!("Failed to browse WebDAV path '{}': {}", path, e))
                })?;
            data.webdav.record_probe(browse_started_at.elapsed(), true);
            Ok(listing)
        },
        |entry| {
            cancel_token.check()?;
            if !is_supported_media_href(&entry.url) {
                return Ok(());
            }

            scanned += 1;
            cancel_token.check()?;
            match crate::decoder::StreamingDecoder::open_with_credentials_and_cancel(
                source_access
                    .media_location(&entry.url)
                    .map_err(AppError::Failed)?,
                source_access.credentials(),
                Some(cancel_token.decode_token()),
            ) {
                Ok(decoder) => {
                    let info = decoder.info().clone();
                    batch.push_metadata(
                        entry.url,
                        info.metadata,
                        info.duration_secs,
                        info.sample_rate,
                        info.channels,
                    );
                }
                Err(crate::decoder::DecoderError::Canceled) => return Err(AppError::Cancelled),
                Err(error) => {
                    let existing_media_id = snapshot
                        .get(&entry.url)
                        .map(|existing| existing.media_id.clone());
                    batch.push_decode_failure(
                        entry.url.clone(),
                        error.to_string(),
                        existing_media_id,
                    );
                    log::warn!("Skipping remote media '{}': {}", entry.url, error);
                }
            }

            if batch.should_flush() {
                batch.flush(data, scan_task_id, &cancel_token)?;
            }
            if scanned.is_multiple_of(LOCAL_SCAN_PROGRESS_INTERVAL) {
                // Progress is advisory; finalization and the scheduler own terminal task/catalog publication.
                persist_library_scan_task(data, scan_task_id, scanned, batch.indexed);
            }
            Ok(())
        },
    ) {
        Ok(traversal) => traversal,
        Err(error) => {
            if cancel_token.is_cancelled() {
                return Err(error);
            }
            batch.flush(data, scan_task_id, &cancel_token)?;
            batch.persist_seen_ids(data, scan_task_id, &cancel_token)?;
            return Err(error);
        }
    };
    batch.flush(data, scan_task_id, &cancel_token)?;
    if let Some(reason) = traversal.partial_reason.as_deref() {
        log::warn!(
            "WebDAV library scan for root {} finished partially: {}",
            root_id,
            reason
        );
    }

    let partial_reason = traversal.partial_reason.or_else(|| {
        batch.first_failure.take().map(|failure| {
            format!(
                "{} remote file(s) could not be indexed: {failure}",
                batch.failed_count
            )
        })
    });
    batch.persist_seen_ids(data, scan_task_id, &cancel_token)?;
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

#[expect(
    clippy::large_enum_variant,
    reason = "Keep scan items in one ordered batch with inline metadata and explicit byte accounting"
)]
enum WebDavScanItem {
    Pending(PendingWebDavMetadata),
    DecodeFailed {
        url: String,
        error: String,
        existing_media_id: Option<String>,
    },
}

struct PendingWebDavMetadata {
    url: String,
    metadata: crate::decoder::TrackMetadata,
    duration_secs: Option<f64>,
    sample_rate: u32,
    channels: usize,
}

struct WebDavScanBatch {
    items: Vec<WebDavScanItem>,
    buffered_bytes: usize,
    seen_media_ids: Vec<String>,
    indexed: u64,
    failed_count: u64,
    first_failure: Option<String>,
}

impl WebDavScanBatch {
    fn new() -> Self {
        Self {
            items: Vec::with_capacity(LOCAL_SCAN_DB_BATCH_SIZE),
            buffered_bytes: 0,
            seen_media_ids: Vec::with_capacity(LOCAL_SCAN_DB_BATCH_SIZE),
            indexed: 0,
            failed_count: 0,
            first_failure: None,
        }
    }

    fn push_metadata(
        &mut self,
        url: String,
        metadata: crate::decoder::TrackMetadata,
        duration_secs: Option<f64>,
        sample_rate: u32,
        channels: usize,
    ) {
        self.buffered_bytes = self
            .buffered_bytes
            .saturating_add(url.len())
            .saturating_add(super::estimated_metadata_bytes(&metadata))
            .saturating_add(std::mem::size_of::<PendingWebDavMetadata>());
        self.items
            .push(WebDavScanItem::Pending(PendingWebDavMetadata {
                url,
                metadata,
                duration_secs,
                sample_rate,
                channels,
            }));
    }

    fn push_decode_failure(
        &mut self,
        url: String,
        error: String,
        existing_media_id: Option<String>,
    ) {
        self.buffered_bytes = self
            .buffered_bytes
            .saturating_add(url.len())
            .saturating_add(error.len())
            .saturating_add(existing_media_id.as_ref().map_or(0, String::len))
            .saturating_add(std::mem::size_of::<WebDavScanItem>());
        self.items.push(WebDavScanItem::DecodeFailed {
            url,
            error,
            existing_media_id,
        });
    }

    fn should_flush(&self) -> bool {
        self.items.len() >= LOCAL_SCAN_DB_BATCH_SIZE
            || self.buffered_bytes >= super::LOCAL_SCAN_DB_BATCH_MAX_BYTES
    }

    fn record_failure(&mut self, url: &str, error: &str) {
        self.failed_count += 1;
        self.first_failure
            .get_or_insert_with(|| format!("{url} ({error})"));
    }

    fn flush(
        &mut self,
        data: &AppState,
        scan_task_id: u64,
        cancel_token: &AnalysisCancelToken,
    ) -> Result<(), AppError> {
        if self.items.is_empty() {
            return Ok(());
        }

        let _commit = cancel_token.commit()?;
        let pending_count = self
            .items
            .iter()
            .filter(|item| matches!(item, WebDavScanItem::Pending(_)))
            .count();
        let row_results = {
            let records = self
                .items
                .iter()
                .filter_map(|item| match item {
                    WebDavScanItem::Pending(record) => {
                        Some(crate::app_database::MediaMetadataScanInput {
                            source_path: &record.url,
                            metadata: &record.metadata,
                            codec: crate::app_database::MediaCodecUpdate::Unchanged,
                            duration_secs: record.duration_secs,
                            sample_rate: Some(record.sample_rate),
                            channels: Some(record.channels),
                            bitrate_bps: None,
                            bits_per_sample: None,
                            mtime: None,
                            created_at: None,
                            size_bytes: None,
                            cover_art_file: None,
                        })
                    }
                    WebDavScanItem::DecodeFailed { .. } => None,
                })
                .collect::<Vec<_>>();
            if records.is_empty() {
                Vec::new()
            } else {
                match data
                    .app_db
                    .record_media_metadata_batch_with_scan_info(&records)
                {
                    Ok(results) => results,
                    Err(error) => {
                        self.items.clear();
                        self.buffered_bytes = 0;
                        return Err(AppError::Failed(format!(
                            "Failed to commit WebDAV media metadata batch: {error}"
                        )));
                    }
                }
            }
        };
        if row_results.len() != pending_count {
            self.items.clear();
            self.buffered_bytes = 0;
            return Err(AppError::Failed(format!(
                "WebDAV metadata batch returned {} row results for {} files",
                row_results.len(),
                pending_count
            )));
        }
        let mut row_results = row_results.into_iter();

        let batch_items = std::mem::replace(
            &mut self.items,
            Vec::with_capacity(LOCAL_SCAN_DB_BATCH_SIZE),
        );
        for item in batch_items {
            match item {
                WebDavScanItem::DecodeFailed {
                    url,
                    error,
                    existing_media_id,
                } => {
                    self.record_failure(&url, &error);
                    if let Some(media_id) = existing_media_id {
                        self.seen_media_ids.push(media_id);
                    }
                }
                WebDavScanItem::Pending(record) => match row_results.next() {
                    Some(Ok(media_id)) => {
                        self.indexed += 1;
                        self.seen_media_ids.push(media_id);
                    }
                    Some(Err(error)) => {
                        log::warn!("Failed to index remote media '{}': {}", record.url, error);
                        self.record_failure(&record.url, &error.to_string());
                    }
                    None => {
                        return Err(AppError::Failed(
                            "WebDAV metadata batch omitted a row result".into(),
                        ));
                    }
                },
            }
        }

        self.buffered_bytes = 0;
        if self.seen_media_ids.len() >= LOCAL_SCAN_DB_BATCH_SIZE {
            data.app_db
                .mark_library_scan_seen_media_ids(scan_task_id, &self.seen_media_ids)
                .map_err(|error| {
                    AppError::Failed(format!(
                        "Failed to persist WebDAV library scan seen set: {error}"
                    ))
                })?;
            self.seen_media_ids.clear();
        }
        Ok(())
    }

    fn persist_seen_ids(
        &mut self,
        data: &AppState,
        scan_task_id: u64,
        cancel_token: &AnalysisCancelToken,
    ) -> Result<(), AppError> {
        if self.seen_media_ids.is_empty() {
            return Ok(());
        }
        let _commit = cancel_token.commit()?;
        data.app_db
            .mark_library_scan_seen_media_ids(scan_task_id, &self.seen_media_ids)
            .map_err(|error| {
                AppError::Failed(format!(
                    "Failed to persist WebDAV library scan seen set: {error}"
                ))
            })?;
        self.seen_media_ids.clear();
        Ok(())
    }
}

fn traverse_webdav_tree<ListDirectory, VisitFile>(
    root_path: &str,
    cancel_token: &AnalysisCancelToken,
    limits: WebDavTraversalLimits,
    mut list_directory: ListDirectory,
    mut visit_file: VisitFile,
) -> Result<WebDavTraversalResult, AppError>
where
    ListDirectory: FnMut(&str, u64) -> Result<crate::webdav::WebDavListing, AppError>,
    VisitFile: FnMut(crate::webdav::DavEntry) -> Result<(), AppError>,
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

        let remaining_entries = limits
            .max_listed_entries
            .saturating_sub(result.listed_entries);
        let listing = list_directory(&path, remaining_entries)?;
        let page_truncated = listing.truncated;
        if started_at.elapsed() >= limits.max_duration {
            result.partial_reason = Some(limits.time_limit_reason());
            break;
        }

        for entry in listing.entries {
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
        if page_truncated {
            result.partial_reason.get_or_insert_with(|| {
                format!(
                    "WebDAV scan reached listing entry limit of {}",
                    limits.max_listed_entries
                )
            });
            break 'walk;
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
        AnalysisCancelToken, WebDavTraversalLimits, normalize_webdav_visit_key,
        traverse_webdav_tree,
    };
    use crate::webdav::{DavEntry, WebDavListing};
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
            |path, _remaining| match normalize_webdav_visit_key(path).as_str() {
                "/" => Ok(listing(vec![dav_entry("/a", true)])),
                "/a" => Ok(listing(vec![dav_entry("/a/b", true)])),
                _ => panic!("depth-limited child must not be listed"),
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(
            depth_result
                .partial_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("maximum depth"))
        );

        let mut visited_files = 0;
        let entry_result = traverse_webdav_tree(
            "/",
            &cancel_token,
            WebDavTraversalLimits {
                max_depth: 8,
                max_listed_entries: 2,
                max_duration: Duration::from_secs(60),
            },
            |_, remaining| {
                assert_eq!(remaining, 2);
                Ok(WebDavListing {
                    entries: vec![dav_entry("/a.flac", false), dav_entry("/b.flac", false)],
                    truncated: true,
                })
            },
            |_| {
                visited_files += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(visited_files, 2);
        assert!(
            entry_result
                .partial_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("entry limit"))
        );

        let time_result = traverse_webdav_tree(
            "/",
            &cancel_token,
            WebDavTraversalLimits {
                max_depth: 8,
                max_listed_entries: 100,
                max_duration: Duration::ZERO,
            },
            |_, _remaining| panic!("expired traversal must not list a directory"),
            |_| Ok(()),
        )
        .unwrap();
        assert!(
            time_result
                .partial_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("time limit"))
        );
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
            |path, _remaining| {
                listed_paths.push(path.to_string());
                if normalize_webdav_visit_key(path) == "/" {
                    Ok(listing(vec![
                        dav_entry("/A/", true),
                        dav_entry("/%61", true),
                        dav_entry("/a", true),
                        dav_entry("https://nas.example.test/a/?token=1", true),
                    ]))
                } else {
                    Ok(listing(vec![dav_entry("/", true)]))
                }
            },
            |_| Ok(()),
        )
        .unwrap();

        assert_eq!(listed_paths, vec!["/".to_string(), "/A/".to_string()]);
        assert_eq!(result.listed_entries, 5);
        assert!(
            result
                .partial_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("ASCII case"))
        );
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

    fn listing(entries: Vec<DavEntry>) -> WebDavListing {
        WebDavListing {
            entries,
            truncated: false,
        }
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
