use crate::app_database::{
    AppDatabase, QueueEntryRecord, QueueEntrySource, QueueSourceAccess, StoredWebDavSource,
    media_id_for_path,
};
use crate::application::AppError;
use crate::player::MediaSourceAccess;
use crate::webdav::normalize_source_key;

use crate::source_policy::validate_path;

pub(crate) struct ResolvedMediaSource {
    pub(crate) path: String,
    pub(crate) identity_path: String,
    pub(crate) cue_range_ticks: Option<(u64, Option<u64>)>,
    pub(crate) cue_range_frames: Option<(u64, u64)>,
    pub(crate) source_key: Option<String>,
    pub(crate) access: MediaSourceAccess,
}

pub(crate) fn resolve_media_source(
    app_db: &AppDatabase,
    raw_path: &str,
    explicit_source_key: Option<&str>,
) -> Result<ResolvedMediaSource, AppError> {
    if explicit_source_key.is_none()
        && let Some(cue) = resolve_cue_media_source(app_db, raw_path)?
    {
        return Ok(cue);
    }
    if let Some(source_key) = explicit_source_key {
        let source_key = normalize_source_key(source_key).map_err(AppError::InvalidInput)?;
        return resolve_configured_source(app_db, raw_path, &source_key);
    }

    let source_keys = app_db.webdav_source_keys_for_media_path(raw_path)?;
    match source_keys.as_slice() {
        [] => Ok(ResolvedMediaSource {
            path: validate_path(raw_path).map_err(AppError::InvalidInput)?,
            identity_path: raw_path.to_string(),
            cue_range_ticks: None,
            cue_range_frames: None,
            source_key: None,
            access: MediaSourceAccess::public_only(),
        }),
        [source_key] => resolve_configured_source(app_db, raw_path, source_key),
        _ => Err(AppError::InvalidInput(
            "Media belongs to multiple WebDAV sources; source_key is required".into(),
        )),
    }
}

pub(crate) fn resolve_public_media_source(raw_path: &str) -> Result<ResolvedMediaSource, AppError> {
    Ok(ResolvedMediaSource {
        path: validate_path(raw_path).map_err(AppError::InvalidInput)?,
        identity_path: raw_path.to_string(),
        cue_range_ticks: None,
        cue_range_frames: None,
        source_key: None,
        access: MediaSourceAccess::public_only(),
    })
}

pub(crate) fn resolve_queue_media_source(
    app_db: &AppDatabase,
    entry: &QueueEntryRecord,
) -> Result<ResolvedMediaSource, AppError> {
    if let QueueEntrySource::MediaServer {
        access:
            QueueSourceAccess::MediaServer {
                server_id,
                item_id,
                revision,
            },
    } = &entry.source
    {
        let config = app_db
            .load_media_server_config(server_id)
            .map_err(map_media_server_error)?
            .ok_or_else(|| {
                AppError::NotFound(format!(
                    "Queue entry {} lost its configured media server",
                    entry.entry_id
                ))
            })?;
        if config.revision != *revision {
            return Err(AppError::Conflict(format!(
                "Queue entry {} belongs to an older media-server configuration",
                entry.entry_id
            )));
        }
        if !matches!(
            config.protocol,
            crate::app_database::MediaServerProtocol::Subsonic
                | crate::app_database::MediaServerProtocol::Navidrome
        ) {
            return Err(AppError::Conflict(
                "Jellyfin/Emby queue sources require asynchronous authentication".into(),
            ));
        }
        return resolve_subsonic_queue_source(config, server_id, item_id, *revision);
    }
    let QueueEntrySource::Path { path, access, .. } = &entry.source else {
        return Err(AppError::Conflict(format!(
            "Queue entry {} has not been resolved",
            entry.entry_id
        )));
    };
    if let Some(cue) = resolve_cue_media_source(app_db, path)? {
        return Ok(cue);
    }

    match access {
        QueueSourceAccess::Public => resolve_public_media_source(path),
        QueueSourceAccess::WebDav { source_key } => {
            resolve_media_source(app_db, path, Some(source_key))
        }
        QueueSourceAccess::MissingWebDav => Err(AppError::NotFound(format!(
            "Queue entry {} lost its configured WebDAV source",
            entry.entry_id
        ))),
        QueueSourceAccess::MediaServer { .. } => Err(AppError::InvalidInput(
            "Media-server access identity requires a media-server queue row".into(),
        )),
    }
}

pub(crate) fn queue_identity_path(entry: &QueueEntryRecord) -> Result<String, AppError> {
    match &entry.source {
        QueueEntrySource::Path { path, .. } => Ok(path.clone()),
        QueueEntrySource::MediaServer {
            access:
                QueueSourceAccess::MediaServer {
                    server_id,
                    item_id,
                    revision,
                },
        } => Ok(format!("media-server:{server_id}:{revision}:{item_id}")),
        _ => Err(AppError::Conflict(format!(
            "Queue entry {} has no resolved playback identity",
            entry.entry_id
        ))),
    }
}

pub(crate) fn validate_queue_media_server_revision(
    app_db: &AppDatabase,
    entry: &QueueEntryRecord,
) -> Result<(), AppError> {
    if let QueueEntrySource::MediaServer {
        access:
            QueueSourceAccess::MediaServer {
                server_id,
                revision,
                ..
            },
    } = &entry.source
    {
        let current = app_db
            .queue_entry_by_id("active", entry.entry_id)?
            .ok_or_else(|| AppError::NotFound("Queue entry no longer exists".into()))?;
        if current.source != entry.source {
            return Err(AppError::Conflict(
                "Queue entry identity changed during server authentication".into(),
            ));
        }
        let config = app_db
            .load_media_server_config(server_id)
            .map_err(map_media_server_error)?
            .ok_or_else(|| {
                AppError::NotFound(format!(
                    "Queue entry {} lost its configured media server",
                    entry.entry_id
                ))
            })?;
        if config.revision != *revision {
            return Err(AppError::Conflict(format!(
                "Queue entry {} belongs to an older media-server configuration",
                entry.entry_id
            )));
        }
    }
    Ok(())
}

pub(crate) async fn resolve_queue_media_source_async(
    state: &std::sync::Arc<crate::application::state::AppState>,
    entry: &QueueEntryRecord,
) -> Result<Option<ResolvedMediaSource>, AppError> {
    let QueueEntrySource::MediaServer {
        access:
            QueueSourceAccess::MediaServer {
                server_id,
                item_id,
                revision,
            },
    } = &entry.source
    else {
        return Ok(None);
    };
    let id = server_id.clone();
    let owner = std::sync::Arc::clone(state);
    let config = state
        .db_jobs
        .clone()
        .spawn_blocking(move |cancel| {
            cancel.check()?;
            owner
                .app_db
                .load_media_server_config(&id)
                .map_err(map_media_server_error)
        })?
        .result()
        .await?
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "Queue entry {} lost its configured media server",
                entry.entry_id
            ))
        })?;
    if config.revision != *revision {
        return Err(AppError::Conflict(format!(
            "Queue entry {} belongs to an older media-server configuration",
            entry.entry_id
        )));
    }
    let resolved = match config.protocol {
        crate::app_database::MediaServerProtocol::Subsonic
        | crate::app_database::MediaServerProtocol::Navidrome => {
            resolve_subsonic_queue_source(config, server_id, item_id, *revision)?
        }
        crate::app_database::MediaServerProtocol::Jellyfin => {
            let api = crate::application::media_servers::configured_jellyfin_api(&config)?;
            let username = config.username.as_deref().ok_or_else(|| {
                AppError::Unauthorized("Media server credentials are missing".into())
            })?;
            let password = config.secret.as_deref().ok_or_else(|| {
                AppError::Unauthorized("Media server credentials are missing".into())
            })?;
            let session = api
                .authenticate(username, password)
                .await
                .map_err(|_| AppError::Upstream("Jellyfin authentication failed".into()))?;
            let stream_url = api.stream_url(item_id).map_err(|_| {
                AppError::Upstream("Jellyfin stream request could not be prepared".into())
            })?;
            let auth = session.stream_authentication().map_err(|_| {
                AppError::Upstream("Jellyfin stream authentication could not be prepared".into())
            })?;
            resolved_server_stream(config, server_id, item_id, *revision, stream_url, auth)?
        }
        crate::app_database::MediaServerProtocol::Emby => {
            let api = crate::application::media_servers::configured_emby_api(&config)?;
            let username = config.username.as_deref().ok_or_else(|| {
                AppError::Unauthorized("Media server credentials are missing".into())
            })?;
            let password = config.secret.as_deref().ok_or_else(|| {
                AppError::Unauthorized("Media server credentials are missing".into())
            })?;
            let session = api
                .authenticate(username, password)
                .await
                .map_err(|_| AppError::Upstream("Emby authentication failed".into()))?;
            let stream_url = api.stream_url(item_id).map_err(|_| {
                AppError::Upstream("Emby stream request could not be prepared".into())
            })?;
            let auth = session.stream_authentication().map_err(|_| {
                AppError::Upstream("Emby stream authentication could not be prepared".into())
            })?;
            resolved_server_stream(config, server_id, item_id, *revision, stream_url, auth)?
        }
    };
    Ok(Some(resolved))
}

fn resolved_server_stream(
    config: crate::app_database::MediaServerConfig,
    server_id: &str,
    item_id: &str,
    revision: u64,
    mut stream_url: reqwest::Url,
    authentication: crate::decoder::HttpRequestAuth,
) -> Result<ResolvedMediaSource, AppError> {
    stream_url.set_query(None);
    stream_url.set_fragment(None);
    let configured_scope = crate::application::media_servers::subsonic_endpoint(&config)?;
    let access = MediaSourceAccess::trusted_server_source(&configured_scope, authentication)
        .map_err(AppError::InvalidInput)?;
    Ok(ResolvedMediaSource {
        path: stream_url.to_string(),
        identity_path: format!("media-server:{server_id}:{revision}:{item_id}"),
        cue_range_ticks: None,
        cue_range_frames: None,
        source_key: None,
        access,
    })
}

fn resolve_subsonic_queue_source(
    config: crate::app_database::MediaServerConfig,
    server_id: &str,
    item_id: &str,
    revision: u64,
) -> Result<ResolvedMediaSource, AppError> {
    let api = crate::application::media_servers::configured_subsonic_api(&config)?;
    let ephemeral = api
        .stream_url(item_id)
        .map_err(|_| AppError::Upstream("Subsonic stream request could not be prepared".into()))?;
    let mut stream_url = reqwest::Url::parse(ephemeral.as_str())
        .map_err(|_| AppError::Upstream("Subsonic stream request could not be prepared".into()))?;
    let authentication = crate::decoder::HttpRequestAuth::query_parameters(
        stream_url
            .query_pairs()
            .map(|(name, value)| (name.into_owned(), value.into_owned())),
    )
    .map_err(|_| {
        AppError::Upstream("Subsonic stream authentication could not be prepared".into())
    })?;
    stream_url.set_query(None);
    stream_url.set_fragment(None);
    let configured_scope = crate::application::media_servers::subsonic_endpoint(&config)?;
    let access = MediaSourceAccess::trusted_server_source(&configured_scope, authentication)
        .map_err(AppError::InvalidInput)?;
    Ok(ResolvedMediaSource {
        path: stream_url.to_string(),
        identity_path: format!("media-server:{server_id}:{revision}:{item_id}"),
        cue_range_ticks: None,
        cue_range_frames: None,
        source_key: None,
        access,
    })
}

fn map_media_server_error(error: crate::app_database::MediaServerError) -> AppError {
    match error {
        crate::app_database::MediaServerError::Database(error) => AppError::Database(error),
        crate::app_database::MediaServerError::InvalidInput(message) => {
            AppError::InvalidInput(message)
        }
        crate::app_database::MediaServerError::Conflict(message) => AppError::Conflict(message),
    }
}

pub(crate) fn resolve_cue_media_source(
    app_db: &AppDatabase,
    identity_path: &str,
) -> Result<Option<ResolvedMediaSource>, AppError> {
    let Some(cue) = app_db.cue_playback_source(identity_path)? else {
        return Ok(None);
    };
    let resolved = resolve_public_media_source(&cue.physical_path)?;
    Ok(Some(ResolvedMediaSource {
        path: resolved.path,
        identity_path: identity_path.to_string(),
        cue_range_ticks: Some((cue.start_tick, cue.end_tick)),
        cue_range_frames: Some(cue.frame_range),
        source_key: None,
        access: resolved.access,
    }))
}

fn resolve_configured_source(
    app_db: &AppDatabase,
    raw_path: &str,
    source_key: &str,
) -> Result<ResolvedMediaSource, AppError> {
    let stored = app_db
        .load_webdav_source_config(source_key)?
        .ok_or_else(|| {
            AppError::NotFound(format!("WebDAV source '{}' does not exist", source_key))
        })?;
    configured_source_access(raw_path, stored)
}

fn configured_source_access(
    raw_path: &str,
    stored: StoredWebDavSource,
) -> Result<ResolvedMediaSource, AppError> {
    let path = stored
        .config
        .normalize_media_url(raw_path)
        .map_err(|error| {
            AppError::InvalidInput(format!(
                "Media URL is not owned by source '{}': {}",
                stored.source_key, error
            ))
        })?;
    let access = MediaSourceAccess::trusted_source(
        &stored.config.base_url,
        stored.config.http_credentials(),
    )
    .map_err(AppError::InvalidInput)?;
    Ok(ResolvedMediaSource {
        path,
        identity_path: raw_path.to_string(),
        cue_range_ticks: None,
        cue_range_frames: None,
        source_key: Some(stored.source_key),
        access,
    })
}

pub(crate) fn same_media_identity(left: &str, right: &str) -> bool {
    media_id_for_path(left) == media_id_for_path(right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::{
        MediaServerProtocol, MediaServerUpsert, QueueEntryError, QueueEntryInput,
        QueueSourceSelection,
    };
    use crate::webdav::WebDavConfig;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
        time::Duration,
    };

    fn tiny_wav() -> Vec<u8> {
        let samples = [0_i16, 8000, 16000, 24000, 16000, 8000, 0, -8000];
        let data_len = (samples.len() * std::mem::size_of::<i16>()) as u32;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&8_000_u32.to_le_bytes());
        bytes.extend_from_slice(&16_000_u32.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    fn five_second_wav() -> Vec<u8> {
        let samples = vec![0_i16; 40_000];
        let data_len = (samples.len() * std::mem::size_of::<i16>()) as u32;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&8_000_u32.to_le_bytes());
        bytes.extend_from_slice(&16_000_u32.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    fn serve_range_audio(
        body: Vec<u8>,
    ) -> (
        String,
        mpsc::Receiver<String>,
        mpsc::Sender<()>,
        thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local stream fixture");
        listener
            .set_nonblocking(true)
            .expect("nonblocking local stream fixture");
        let address = listener.local_addr().expect("stream fixture address");
        let endpoint = format!("http://{address}/dav/");
        let (request_tx, request_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            loop {
                if stop_rx.try_recv().is_ok() {
                    break;
                }
                let (mut socket, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("accept stream fixture request: {error}"),
                };
                socket
                    .set_nonblocking(false)
                    .expect("blocking accepted stream socket");
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .expect("set stream fixture request timeout");
                let mut request = Vec::new();
                let mut chunk = [0_u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let count = socket
                        .read(&mut chunk)
                        .expect("read stream fixture request");
                    if count == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..count]);
                }
                let request = String::from_utf8(request).expect("ASCII HTTP request");
                request_tx
                    .send(request.clone())
                    .expect("capture stream fixture request");
                let range = request
                    .lines()
                    .find(|line| line.to_ascii_lowercase().starts_with("range:"))
                    .expect("Core must use Range requests")
                    .split_once(':')
                    .unwrap()
                    .1
                    .trim()
                    .strip_prefix("bytes=")
                    .expect("byte range unit");
                let (start, end) = range.split_once('-').expect("range bounds");
                let start = start.parse::<usize>().expect("range start");
                let end = end.parse::<usize>().expect("range end");
                assert!(start <= end && end < body.len());
                let range_body = &body[start..=end];
                write!(
                socket,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                range_body.len()
            )
            .expect("write partial response headers");
                socket
                    .write_all(range_body)
                    .expect("write partial response body");
            }
        });
        (endpoint, request_rx, stop_tx, server)
    }

    fn serve_jellyfin_audio(
        body: Vec<u8>,
    ) -> (
        String,
        mpsc::Receiver<String>,
        mpsc::Sender<()>,
        thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/dav/", listener.local_addr().unwrap());
        let (request_tx, request_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            loop {
                if stop_rx.try_recv().is_ok() {
                    break;
                }
                let (mut socket, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("accept auth fixture: {error}"),
                };
                socket.set_nonblocking(false).unwrap();
                let mut request = Vec::new();
                let mut chunk = [0_u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let count = socket.read(&mut chunk).unwrap();
                    if count == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..count]);
                }
                let request = String::from_utf8(request).unwrap();
                request_tx.send(request.clone()).unwrap();
                if request.contains("/Users/AuthenticateByName") {
                    let response = b"{\"AccessToken\":\"fixture-token\",\"User\":{\"Id\":\"u\"}}";
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        response.len()
                    )
                    .unwrap();
                    socket.write_all(response).unwrap();
                    continue;
                }
                assert!(
                    request
                        .to_ascii_lowercase()
                        .contains("x-emby-token: fixture-token")
                );
                let range = request
                    .lines()
                    .find(|line| line.to_ascii_lowercase().starts_with("range:"))
                    .unwrap()
                    .split_once(':')
                    .unwrap()
                    .1
                    .trim()
                    .strip_prefix("bytes=")
                    .unwrap();
                let (start, end) = range.split_once('-').unwrap();
                let start = start.parse::<usize>().unwrap();
                let end = end.parse::<usize>().unwrap();
                let range_body = &body[start..=end];
                write!(socket, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len(), range_body.len()).unwrap();
                socket.write_all(range_body).unwrap();
            }
        });
        (endpoint, request_rx, stop_tx, server)
    }

    #[test]
    fn same_media_identity_normalizes_windows_paths() {
        assert!(same_media_identity(
            r"D:\Music\Artist\Track.FLAC",
            r"\\?\D:\Music\Artist\Track.flac"
        ));
    }

    fn add_webdav_membership(
        db: &AppDatabase,
        source_key: &str,
        base_url: &str,
        root_path: &str,
        media_url: &str,
        scan_task_id: u64,
    ) {
        db.upsert_webdav_source(
            source_key,
            source_key,
            &WebDavConfig {
                base_url: base_url.to_string(),
                username: Some(source_key.to_string()),
                password: Some(format!("{source_key}-secret")),
            },
            false,
        )
        .unwrap();
        let root_id = db
            .upsert_library_root(
                Some(source_key),
                root_path,
                crate::app_database::LibraryRootSourceKind::WebDav,
                source_key,
                crate::app_database::LibraryRootScanStatus::Completed,
            )
            .unwrap();
        let media_id = db.record_media_stub(media_url).unwrap();
        db.begin_library_scan_seen_set(scan_task_id).unwrap();
        db.mark_library_scan_seen_media_ids(scan_task_id, &[media_id])
            .unwrap();
        db.finalize_library_root_scan(root_id, scan_task_id, scan_task_id)
            .unwrap();
    }

    #[test]
    fn explicit_source_binds_credentials_to_its_collection() {
        let db = AppDatabase::in_memory().unwrap();
        db.upsert_webdav_source(
            "nas",
            "NAS",
            &WebDavConfig {
                base_url: "http://127.0.0.1:8123/dav/music".to_string(),
                username: Some("alice".to_string()),
                password: Some("secret".to_string()),
            },
            true,
        )
        .unwrap();

        let resolved = resolve_media_source(
            &db,
            "http://127.0.0.1:8123/dav/music/album/song.flac",
            Some("nas"),
        )
        .unwrap();
        assert_eq!(resolved.source_key.as_deref(), Some("nas"));
        assert!(resolved.access.has_credentials());

        assert!(
            resolve_media_source(
                &db,
                "http://127.0.0.1:8123/dav/music-archive/song.flac",
                Some("nas"),
            )
            .is_err()
        );
        assert!(
            resolve_media_source(
                &db,
                "http://127.0.0.1:8124/dav/music/song.flac",
                Some("nas"),
            )
            .is_err()
        );
    }

    #[test]
    fn public_url_never_inherits_configured_credentials() {
        let db = AppDatabase::in_memory().unwrap();
        db.upsert_webdav_source(
            "nas",
            "NAS",
            &WebDavConfig {
                base_url: "https://nas.example.test/dav".to_string(),
                username: Some("alice".to_string()),
                password: Some("secret".to_string()),
            },
            true,
        )
        .unwrap();

        let resolved = resolve_media_source(&db, "https://example.com/song.flac", None).unwrap();
        assert!(resolved.source_key.is_none());
        assert!(!resolved.access.has_credentials());
    }

    #[test]
    fn unique_library_membership_recovers_configured_access() {
        let db = AppDatabase::in_memory().unwrap();
        let media_url = "http://127.0.0.1:8123/dav/music/album/song.flac";
        add_webdav_membership(
            &db,
            "nas",
            "http://127.0.0.1:8123/dav/music",
            "/nas",
            media_url,
            1,
        );

        let resolved = resolve_media_source(&db, media_url, None).unwrap();

        assert_eq!(resolved.source_key.as_deref(), Some("nas"));
        assert!(resolved.access.has_credentials());
    }

    #[test]
    fn ambiguous_library_memberships_require_explicit_source_identity() {
        let db = AppDatabase::in_memory().unwrap();
        let media_url = "https://shared.example.test/dav/music/song.flac";
        add_webdav_membership(
            &db,
            "first",
            "https://shared.example.test/dav/music",
            "/first",
            media_url,
            1,
        );
        add_webdav_membership(
            &db,
            "second",
            "https://shared.example.test/dav/music",
            "/second",
            media_url,
            2,
        );

        let error = resolve_media_source(&db, media_url, None)
            .err()
            .expect("ambiguous membership must fail closed");

        assert!(
            matches!(error, AppError::InvalidInput(message) if message.contains("multiple WebDAV sources"))
        );
        let explicit = resolve_media_source(&db, media_url, Some("second")).unwrap();
        assert_eq!(explicit.source_key.as_deref(), Some("second"));
    }

    #[test]
    fn ncm_mapping_excludes_webdav_membership_from_credential_resolution() {
        let db = AppDatabase::in_memory().unwrap();
        let media_url = "https://media.example.test/dav/music/song.flac";
        add_webdav_membership(
            &db,
            "nas",
            "https://media.example.test/dav/music",
            "/nas",
            media_url,
            1,
        );
        db.record_online_track_source(media_url, crate::TrackId::Ncm(42), None)
            .unwrap();

        let resolved = resolve_media_source(&db, media_url, None).unwrap();

        assert!(resolved.source_key.is_none());
        assert!(!resolved.access.has_credentials());
    }

    #[test]
    fn inferred_queue_access_is_fixed_before_new_membership() {
        let db = AppDatabase::in_memory().unwrap();
        let media_url = "https://media.example.test/dav/music/song.flac";
        db.append_queue_entry_with_source(
            "active",
            &QueueEntryInput::path(media_url, QueueSourceSelection::WebDavInfer),
        )
        .unwrap();
        add_webdav_membership(
            &db,
            "nas",
            "https://media.example.test/dav/music",
            "/nas",
            media_url,
            1,
        );
        let entry = db.list_queue_entries("active").unwrap().remove(0);
        let queued = resolve_queue_media_source(&db, &entry).unwrap();
        assert!(queued.source_key.is_none());
        assert!(!queued.access.has_credentials());
        assert!(
            resolve_media_source(&db, media_url, None)
                .unwrap()
                .access
                .has_credentials()
        );
    }

    #[test]
    fn inferred_queue_access_rejects_ambiguous_membership_at_insert() {
        let db = AppDatabase::in_memory().unwrap();
        let media_url = "https://shared.example.test/dav/music/song.flac";
        add_webdav_membership(
            &db,
            "first",
            "https://shared.example.test/dav/music",
            "/first",
            media_url,
            1,
        );
        add_webdav_membership(
            &db,
            "second",
            "https://shared.example.test/dav/music",
            "/second",
            media_url,
            2,
        );

        let error = db
            .append_queue_entry_with_source(
                "active",
                &QueueEntryInput::path(media_url, QueueSourceSelection::WebDavInfer),
            )
            .unwrap_err();

        assert!(matches!(
            error,
            QueueEntryError::InvalidInput(message)
                if message.contains("ambiguous WebDAV source ownership")
        ));
        assert!(db.list_queue_entries("active").unwrap().is_empty());
    }

    #[test]
    fn explicit_public_resolution_ignores_webdav_membership() {
        let db = AppDatabase::in_memory().unwrap();
        let media_url = "https://media.example.test/dav/music/song.flac";
        add_webdav_membership(
            &db,
            "nas",
            "https://media.example.test/dav/music",
            "/nas",
            media_url,
            1,
        );

        let resolved = resolve_public_media_source(media_url).unwrap();

        assert!(resolved.source_key.is_none());
        assert!(!resolved.access.has_credentials());

        db.append_queue_entry_with_source(
            "active",
            &QueueEntryInput::path(media_url, QueueSourceSelection::Public),
        )
        .unwrap();
        let entry = db.list_queue_entries("active").unwrap().remove(0);
        assert!(matches!(
            entry.source,
            crate::app_database::QueueEntrySource::Path {
                access: crate::app_database::QueueSourceAccess::Public,
                ..
            }
        ));
        let queued = resolve_queue_media_source(&db, &entry).unwrap();
        assert!(queued.source_key.is_none());
        assert!(!queued.access.has_credentials());
    }

    #[test]
    fn duplicate_url_queue_entries_resolve_their_persisted_source_credentials() {
        let db = AppDatabase::in_memory().unwrap();
        let shared_url = "https://shared.example.test/dav/music/song.flac";
        for source_key in ["first", "second"] {
            db.upsert_webdav_source(
                source_key,
                source_key,
                &WebDavConfig {
                    base_url: "https://shared.example.test/dav/music".to_string(),
                    username: Some(format!("{source_key}-user")),
                    password: Some(format!("{source_key}-secret")),
                },
                source_key == "first",
            )
            .unwrap();
        }
        db.replace_queue_entries_with_sources(
            "active",
            &[
                QueueEntryInput::path(
                    shared_url,
                    QueueSourceSelection::WebDavExplicit("first".into()),
                ),
                QueueEntryInput::path(
                    shared_url,
                    QueueSourceSelection::WebDavExplicit("second".into()),
                ),
            ],
        )
        .unwrap();

        let entries = db.list_queue_entries("active").unwrap();
        let first = resolve_queue_media_source(&db, &entries[0]).unwrap();
        let second = resolve_queue_media_source(&db, &entries[1]).unwrap();
        assert_eq!(
            first
                .access
                .credentials()
                .map(|credentials| &credentials.username),
            Some(&"first-user".to_string())
        );
        assert_eq!(
            second
                .access
                .credentials()
                .map(|credentials| &credentials.username),
            Some(&"second-user".to_string())
        );
    }

    #[test]
    fn subsonic_media_server_queue_opens_core_range_stream_with_ephemeral_auth() {
        let (endpoint, requests, stop_server, server) = serve_range_audio(tiny_wav());
        let parsed_endpoint = reqwest::Url::parse(&endpoint).unwrap();
        let origin = parsed_endpoint.origin().ascii_serialization();
        let db = AppDatabase::in_memory().unwrap();
        let config = MediaServerUpsert {
            server_id: "library".into(),
            protocol: MediaServerProtocol::Navidrome,
            origin: origin.clone(),
            base_path: "/dav".into(),
            display_name: "Fixture Navidrome".into(),
            username: Some("fixture-user".into()),
            secret: Some("fixture-password".into()),
            is_default: true,
        };
        let saved = db.upsert_media_server(&config).unwrap();
        db.append_queue_entry_with_source(
            "active",
            &QueueEntryInput::media_server("library", "song-42", saved.revision),
        )
        .unwrap();
        let entry = db.list_queue_entries("active").unwrap().remove(0);
        let resolved = resolve_queue_media_source(&db, &entry).unwrap();
        let source_url = reqwest::Url::parse(&resolved.path).unwrap();
        assert_eq!(source_url.origin().ascii_serialization(), origin);
        assert_eq!(source_url.path(), "/dav/rest/stream");
        assert!(source_url.query().is_none());
        assert!(resolved.identity_path.contains("library"));
        assert!(resolved.identity_path.contains("song-42"));
        assert!(!resolved.identity_path.contains("fixture-password"));

        let authentication = resolved.access.request_authentication().unwrap();
        assert!(!format!("{authentication:?}").contains("fixture-password"));
        let decoder = crate::decoder::StreamingDecoder::open_with_policy_and_auth_and_cancel(
            crate::decoder::MediaLocation::http(&resolved.path).unwrap(),
            Some(&authentication),
            None,
            resolved.access.http_policy(),
        )
        .unwrap();
        assert_eq!(decoder.info().sample_rate, 8_000);
        stop_server.send(()).unwrap();
        server.join().unwrap();

        let request = requests.recv_timeout(Duration::from_secs(1)).unwrap();
        let target = request.split_whitespace().nth(1).unwrap();
        assert!(target.starts_with("/dav/rest/stream?"));
        assert!(target.contains("u=fixture-user"));
        assert!(target.contains("id=song-42"));
        assert!(target.contains("&t="));
        assert!(target.contains("&s="));
        assert!(!request.contains("fixture-password"));
    }

    #[test]
    fn jellyfin_media_server_queue_opens_core_range_stream_with_header_auth() {
        let (endpoint, requests, stop_server, server) = serve_jellyfin_audio(five_second_wav());
        let origin = reqwest::Url::parse(&endpoint)
            .unwrap()
            .origin()
            .ascii_serialization();
        let directory =
            std::env::temp_dir().join(format!("jellyfin-queue-range-{}", rand::random::<u64>()));
        let (owner, services) = crate::application::AppRuntime::start(
            crate::application::AppOptions::in_directory(&directory),
        )
        .unwrap();
        let state = services.state().unwrap();
        let saved = state
            .app_db
            .upsert_media_server(&MediaServerUpsert {
                server_id: "jellyfin".into(),
                protocol: MediaServerProtocol::Jellyfin,
                origin,
                base_path: "/dav".into(),
                display_name: "Fixture Jellyfin".into(),
                username: Some("user".into()),
                secret: Some("password".into()),
                is_default: true,
            })
            .unwrap();
        state
            .app_db
            .append_queue_entry_with_source(
                "active",
                &QueueEntryInput::media_server("jellyfin", "song-7", saved.revision),
            )
            .unwrap();
        state
            .app_db
            .append_queue_entry_with_source(
                "active",
                &QueueEntryInput::media_server("jellyfin", "song-8", saved.revision),
            )
            .unwrap();

        state
            .app_db
            .append_queue_entry_with_source(
                "active",
                &QueueEntryInput::media_server("jellyfin", "song-9", saved.revision),
            )
            .unwrap();

        state
            .app_db
            .append_queue_entry_with_source(
                "active",
                &QueueEntryInput::media_server("jellyfin", "song-10", saved.revision),
            )
            .unwrap();

        let entries = state.app_db.list_queue_entries("active").unwrap();
        let entry = entries[0].clone();
        let next = entries[1].clone();
        let restore = entries[2].clone();
        let manual_next = entries[3].clone();

        let snapshot = services
            .queue()
            .play(Some(entry.entry_id), None)
            .unwrap()
            .blocking_result()
            .unwrap();
        let expected_identity = format!("media-server:jellyfin:{}:song-7", saved.revision);
        assert_eq!(
            snapshot.file_path.as_deref(),
            Some(expected_identity.as_str())
        );
        assert_eq!(
            state.player_shared.current_queue_entry_id(),
            Some(entry.entry_id)
        );
        let load_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while state
            .player_shared
            .loading
            .is_loading
            .load(std::sync::atomic::Ordering::Acquire)
            && std::time::Instant::now() < load_deadline
        {
            thread::sleep(Duration::from_millis(10));
        }
        services
            .queue()
            .preload(
                crate::application::queue::QueueSource {
                    path: expected_identity,
                    source_key: None,
                },
                Some(next.entry_id),
            )
            .unwrap()
            .blocking_result()
            .unwrap();
        let mut captured = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            match requests.recv_timeout(Duration::from_millis(50)) {
                Ok(request) => {
                    let preloaded_range = request
                        .to_ascii_lowercase()
                        .contains("x-emby-token: fixture-token")
                        && request.contains("/dav/Audio/song-8/stream")
                        && request.to_ascii_lowercase().contains("range: bytes=");
                    captured.push(request);
                    if preloaded_range {
                        break;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        crate::application::playback::load::restore_queue_entry(
            &state,
            restore.clone(),
            crate::player::PlayerState::Paused,
            0.0,
        )
        .unwrap();
        let restore_deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let current = state.player_shared.current_queue_entry_id();
            let loading = state
                .player_shared
                .loading
                .is_loading
                .load(std::sync::atomic::Ordering::Acquire);
            if current == Some(restore.entry_id) && !loading {
                break;
            }
            assert!(
                std::time::Instant::now() < restore_deadline,
                "media-server restore did not commit"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            state.player_shared.state.load(),
            crate::player::PlayerState::Paused
        );
        let mut restore_range_seen = false;
        let restore_request_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < restore_request_deadline {
            match requests.recv_timeout(Duration::from_millis(50)) {
                Ok(request) => {
                    restore_range_seen |= request.contains("/dav/Audio/song-9/stream")
                        && request
                            .to_ascii_lowercase()
                            .contains("x-emby-token: fixture-token")
                        && request.to_ascii_lowercase().contains("range: bytes=");
                    captured.push(request);
                    if restore_range_seen {
                        break;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(
            restore_range_seen,
            "startup-style restore did not open authenticated Range stream"
        );

        let next_result = services.queue().next().unwrap().blocking_result().unwrap();
        assert!(!next_result.from_preload);
        assert_eq!(
            next_result.snapshot.file_path.as_deref(),
            Some(format!("media-server:jellyfin:{}:song-10", saved.revision).as_str())
        );
        assert_eq!(
            state.player_shared.current_queue_entry_id(),
            Some(manual_next.entry_id)
        );
        let mut manual_next_range_seen = false;
        let manual_next_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < manual_next_deadline {
            match requests.recv_timeout(Duration::from_millis(50)) {
                Ok(request) => {
                    manual_next_range_seen |= request.contains("/dav/Audio/song-10/stream")
                        && request
                            .to_ascii_lowercase()
                            .contains("x-emby-token: fixture-token")
                        && request.to_ascii_lowercase().contains("range: bytes=");
                    captured.push(request);
                    if manual_next_range_seen {
                        break;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        stop_server.send(()).unwrap();
        server.join().unwrap();
        assert!(
            manual_next_range_seen,
            "manual-next fallback omitted authenticated Range open"
        );

        assert!(
            captured
                .iter()
                .any(|request| request.contains("AuthenticateByName"))
        );
        assert!(captured.iter().any(|request| {
            request
                .to_ascii_lowercase()
                .contains("x-emby-token: fixture-token")
                && request.contains("/dav/Audio/song-7/stream")
                && request.to_ascii_lowercase().contains("range: bytes=")
        }));
        assert!(captured.iter().any(|request| {
            request
                .to_ascii_lowercase()
                .contains("x-emby-token: fixture-token")
                && request.contains("/dav/Audio/song-8/stream")
                && request.to_ascii_lowercase().contains("range: bytes=")
        }));

        drop(state);
        drop(services);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn media_server_queue_resolver_fails_closed_on_deleted_or_changed_config() {
        let db = AppDatabase::in_memory().unwrap();
        let upsert = |display_name: &str| MediaServerUpsert {
            server_id: "library".into(),
            protocol: MediaServerProtocol::Subsonic,
            origin: "https://music.example.test".into(),
            base_path: String::new(),
            display_name: display_name.into(),
            username: Some("alice".into()),
            secret: Some("fixture-secret".into()),
            is_default: false,
        };
        let initial = db.upsert_media_server(&upsert("Music")).unwrap();
        db.append_queue_entry_with_source(
            "active",
            &QueueEntryInput::media_server("library", "song-42", initial.revision),
        )
        .unwrap();
        let entry = db.list_queue_entries("active").unwrap().remove(0);
        assert_eq!(
            queue_identity_path(&entry).unwrap(),
            format!("media-server:library:{}:song-42", initial.revision)
        );
        let resolved = resolve_queue_media_source(&db, &entry).unwrap();
        let stream_url = reqwest::Url::parse(&resolved.path).unwrap();
        assert_eq!(stream_url.path(), "/rest/stream");
        assert!(stream_url.query().is_none());
        assert_eq!(
            resolved.identity_path,
            format!("media-server:library:{}:song-42", initial.revision)
        );
        let authentication = resolved.access.request_authentication().unwrap();
        assert!(!format!("{authentication:?}").contains("fixture-secret"));
        assert!(!resolved.identity_path.contains("token"));

        db.upsert_media_server(&upsert("Music Renamed")).unwrap();
        let stale_error = resolve_queue_media_source(&db, &entry).err().unwrap();
        assert!(matches!(
            stale_error,
            AppError::Conflict(message) if message.contains("older media-server configuration")
        ));

        db.delete_media_server("library").unwrap();
        let missing_error = resolve_queue_media_source(&db, &entry).err().unwrap();
        assert!(matches!(
            missing_error,
            AppError::NotFound(message) if message.contains("lost its configured media server")
        ));

        let jellyfin = MediaServerUpsert {
            server_id: "jellyfin".into(),
            protocol: MediaServerProtocol::Jellyfin,
            origin: "https://media.example.test".into(),
            base_path: String::new(),
            display_name: "Jellyfin".into(),
            username: Some("alice".into()),
            secret: Some("fixture-secret".into()),
            is_default: false,
        };
        let revision = db.upsert_media_server(&jellyfin).unwrap().revision;
        db.append_queue_entry_with_source(
            "jellyfin-test",
            &QueueEntryInput::media_server("jellyfin", "movie-1", revision),
        )
        .unwrap();
        let jellyfin_entry = db.list_queue_entries("jellyfin-test").unwrap().remove(0);
        assert!(matches!(
            resolve_queue_media_source(&db, &jellyfin_entry),
            Err(AppError::Conflict(message)) if message.contains("asynchronous authentication")
        ));
    }
}
