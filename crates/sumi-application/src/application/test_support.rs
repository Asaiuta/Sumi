//! Local fixtures for application and adapter tests.
use super::{analysis::AnalysisRuntime, state::*};
use crate::runtime::{FILE_NETWORK_SETTINGS, FILE_ONLINE_SETTINGS};
use crate::{
    app_database::AppDatabase, audio_settings::AudioSettingsCoordinator, player::AudioPlayer,
    runtime::RuntimePaths, webdav::WebDavConfig,
};
use parking_lot::Mutex;
use std::sync::{Arc, atomic::AtomicU64};

pub(crate) fn test_app_state_for_analysis(
    temp_dir: &std::path::Path,
    analysis_timeout_secs: u64,
    analysis_concurrency: usize,
) -> Arc<AppState> {
    let runtime_paths = RuntimePaths {
        app_data_dir: temp_dir.to_path_buf(),
        cache_dir: temp_dir.join("cache"),
        cover_cache_dir: temp_dir.join("cache/local-cover-art"),
        log_dir: temp_dir.join("logs"),
        settings_path: temp_dir.join("settings.json"),
        loudness_db_path: temp_dir.join("loudness.db"),
        app_db_path: temp_dir.join("app.db"),
    };
    runtime_paths.ensure().unwrap();

    let app_db = Arc::new(AppDatabase::in_memory().unwrap());
    let closing = crate::application::jobs::Cancellation::default();
    let analysis_runtime = Arc::new(
        AnalysisRuntime::start(
            analysis_concurrency.max(1),
            analysis_concurrency.max(1),
            analysis_timeout_secs,
            closing.clone(),
        )
        .unwrap(),
    );
    let job_runtime = analysis_runtime.handle().expect("test runtime");
    let db_jobs = Arc::new(crate::application::jobs::Jobs::new(job_runtime.clone(), 64));
    let player = AudioPlayer::new(crate::config::EngineSettings::default()).expect("player");
    // Startup queues preload cancellation; drain it before tests publish synthetic sessions.
    player.wait_for_commands();
    let changes = Arc::new(super::changes::Changes::default());
    let analysis_tasks =
        super::analysis::tasks::TaskRegistry::new(app_db.clone(), changes.clone(), 8, 60).unwrap();
    let network_settings = Arc::new(super::settings_file::SettingsFile::<
        super::network::NetworkSettings,
    >::load(
        runtime_paths.app_data_dir.join(FILE_NETWORK_SETTINGS)
    ));
    let network_config = network_settings.get();
    // Async tests also use this synchronous fixture. Both constructors build
    // blocking reqwest clients and must run outside the test's Tokio runtime.
    let (network_clients, ncm_audio_cache) = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let clients = super::network::NetworkHttpClients::build(&network_config)
                    .expect("test HTTP clients");
                let cache = super::online::audio_cache::NcmAudioCache::new(
                    runtime_paths.cache_dir.clone(),
                    super::online::audio_cache::DEFAULT_NCM_AUDIO_CACHE_MAX_BYTES,
                    true,
                );
                cache.set_client(clients.audio_cache.clone());
                (Arc::new(clients), Arc::new(cache))
            })
            .join()
            .expect("test HTTP client initialization")
    });
    let ncm_client = Arc::new(sumi_ncm_api::NcmApiClient::new().expect("NCM client"));
    ncm_client.set_http_client(network_clients.ncm.clone());
    ncm_client.set_real_ip_enabled(network_config.netease_real_ip);
    let lastfm = Arc::new(super::lastfm_integration::LastFmIntegration::new(
        runtime_paths.app_data_dir.clone(),
        None,
        None,
    ));
    Arc::new(AppState {
        changes,
        event_jobs: crate::application::ordered::OrderedJobs::new("sumi-test-events", 8)
            .expect("test event queue"),
        event_failure: Mutex::new(None),
        closing,
        control: crate::application::ordered::OrderedJobs::new("sumi-test-control", 64)
            .expect("test control queue"),
        db_jobs: Arc::clone(&db_jobs),
        lyric_library: Default::default(),
        tag_jobs: crate::application::jobs::Jobs::new(job_runtime.clone(), 1),
        recognition_jobs: Arc::new(crate::application::jobs::Jobs::new(
            job_runtime.clone(),
            super::recognition::JOB_CAPACITY,
        )),
        player_shared: player.shared_state(),
        player: Mutex::new(player),
        webdav: super::webdav::WebDavState::new(WebDavConfig::default()),
        app_db,
        audio_settings: AudioSettingsCoordinator::new(Arc::new(Mutex::new(
            crate::settings::SettingsManager::with_defaults(
                runtime_paths.settings_path.clone(),
                crate::config::EngineSettings::application_defaults(),
            ),
        ))),
        analysis: AnalysisState {
            background_jobs: crate::application::jobs::Jobs::new(
                job_runtime.clone(),
                analysis_concurrency.max(1),
            ),
            loudness_db: None,
            runtime: analysis_runtime,
        },
        analysis_tasks,
        library_scans: super::analysis::library_scheduler::LibraryScans::new(
            job_runtime.clone(),
            1,
            1,
            1024 * 1024,
        ),
        startup_ready_ms: AtomicU64::new(0),
        cache_max_bytes: 1024 * 1024,
        playback: PlaybackDomainState {
            radio: Default::default(),
            heartbeat_user: AtomicU64::new(0),
            ab_loop: Default::default(),
            sleep_timer: Default::default(),
            queue_preparation: Mutex::new(None),
            queue_source_refresh_attempt: Mutex::new(None),
            queue_load_autoplay: std::sync::atomic::AtomicBool::new(false),
            jobs: crate::application::jobs::Jobs::new(job_runtime.clone(), 8),
            intent: Default::default(),
            active_session_id: Mutex::new(None),
            ncm_scrobble: Mutex::new(NcmScrobbleState::default()),
            lastfm_scrobble: Mutex::new(Default::default()),
            listening: Mutex::new(Default::default()),
        },
        online: OnlineDomainState {
            stream_qualities: Default::default(),
            motion_cache_epoch: Default::default(),
            cover_cache_epoch: Default::default(),
            remote_cover_writes: Default::default(),
            daily: Default::default(),
            account_revision: std::sync::atomic::AtomicU64::new(0),
            account_renewal: Default::default(),
            uploads: Default::default(),
            jobs: Arc::new(crate::application::jobs::Jobs::new(job_runtime.clone(), 32)),
            cache_jobs: Arc::new(crate::application::jobs::Jobs::new(job_runtime.clone(), 2)),
            ncm_client,
            ncm_audio_cache,
            online_settings: Arc::new(super::settings_file::SettingsFile::<
                super::online::OnlineSettings,
            >::load(
                runtime_paths.app_data_dir.join(FILE_ONLINE_SETTINGS)
            )),
        },
        downloads: Default::default(),
        network: NetworkDomainState {
            settings: network_settings,
            clients: arc_swap::ArcSwap::from(network_clients),
        },
        lastfm,
        lastfm_jobs: Arc::new(crate::application::jobs::Jobs::new(job_runtime.clone(), 8)),
        lastfm_settings: super::settings_file::SettingsFile::load(
            runtime_paths
                .app_data_dir
                .join(super::lastfm_settings::FILE_LASTFM_SETTINGS),
        ),
        media_server_jobs: Arc::new(crate::application::jobs::Jobs::new(job_runtime.clone(), 4)),
        download_settings: super::settings_file::SettingsFile::load(
            runtime_paths
                .app_data_dir
                .join(crate::runtime::FILE_DOWNLOAD_SETTINGS),
        ),
        library_watch: super::library_watch::WatchState::load(&runtime_paths.app_data_dir),
        runtime_paths,
    })
}

/// Sample value of the track staged by [`stage_ready_gapless_preload`].
pub(crate) const STAGED_NEXT_SAMPLE: f32 = 0.25;

/// Leave `shared` at the end of a windowed track with a ready successor.
pub(crate) fn stage_ready_gapless_preload(
    shared: &crate::player::SharedState,
    path: &str,
    entry_id: i64,
) {
    use crate::player::streaming::{
        memory::DecodedMemoryOwner,
        pcm_window::{PcmWindow, geometry::PcmWindowGeometry},
        rt_view::{
            PendingPreloadIdentity, ProducerSnapshot, StreamingDecodeState, StreamingRtView,
            WindowIdentitySnapshot,
        },
    };
    use std::sync::atomic::Ordering;

    let geometry = PcmWindowGeometry::for_slot_count(2, 1).expect("test window geometry");
    let make_rt = |sample, owner| {
        let parts = PcmWindow::create(geometry, 1, 0, owner).expect("test PCM window");
        let mut writer = parts.writer;
        let mut slot = writer
            .try_claim_owned(1, 0, 0)
            .expect("claim test PCM slot");
        slot.append_interleaved(&vec![sample; geometry.slot_samples()])
            .expect("fill test PCM slot");
        slot.publish().expect("publish test PCM slot");

        let rt = Arc::new(StreamingRtView::new());
        rt.install_window(Some(parts.window));
        rt.publish_identity(WindowIdentitySnapshot {
            generation: shared.loading.load_generation.load(Ordering::Acquire),
            epoch: 1,
            active: true,
        });
        rt.publish_producer(ProducerSnapshot {
            retained_start_frame: 0,
            produced_end_frame: geometry.slot_frames() as u64,
            decode_state: StreamingDecodeState::EndOfStream,
        });
        rt
    };

    let active = make_rt(0.5, DecodedMemoryOwner::ActiveWindow);
    active.publish_producer(ProducerSnapshot {
        retained_start_frame: 0,
        produced_end_frame: 2,
        decode_state: StreamingDecodeState::EndOfStream,
    });
    shared.publish_windowed_session_rt(Some(active));
    shared
        .streaming
        .windowed_streaming_enabled
        .store(true, Ordering::Release);
    shared
        .streaming
        .streaming_active
        .store(true, Ordering::Release);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(0, Ordering::Release);
    shared.total_frames.store(2, Ordering::Release);
    shared.sample_rate.store(44_100, Ordering::Release);
    shared.channels.store(2, Ordering::Release);
    shared.state.store(crate::player::PlayerState::Playing);
    let generation = shared
        .begin_preload(path.to_string(), Some(entry_id))
        .expect("begin preload");
    let _publication = shared
        .lock_preload_publication(generation)
        .expect("preload publication");
    let pending = make_rt(
        f64::from(STAGED_NEXT_SAMPLE),
        DecodedMemoryOwner::PendingPlayback,
    );
    pending.publish_pending_preload_identity(PendingPreloadIdentity {
        load_generation: shared.loading.load_generation.load(Ordering::Acquire),
        preload_generation: generation,
        queue_entry_id: Some(entry_id),
    });
    shared
        .preload
        .streaming_pending_total_frames
        .store(geometry.slot_frames() as u64, Ordering::Release);
    shared
        .preload
        .streaming_pending_channels
        .store(2, Ordering::Release);
    *shared.pending_metadata.write() = Some(crate::decoder::TrackMetadata {
        title: Some(path.to_string()),
        ..Default::default()
    });
    shared.preload.windowed_pending_rt.store(Some(pending));
    assert!(shared.publish_pending_preload_owner(generation));
}

/// Run one output callback that crosses the current track's last frame. The
/// second half of the returned block is whatever followed the boundary.
pub(crate) fn render_across_track_end(shared: &crate::player::SharedState) -> [f32; 8] {
    let mut chain = crate::processor::DspChain::with_capacity(0, 44_100).expect("dsp chain");
    let loudness = Arc::new(crate::processor::AtomicLoudnessState::default());
    let mut scratch = crate::player::CallbackScratch::new(2);
    let mut output = [0.0; 8];
    crate::player::audio_callback_lockfree(
        &mut output,
        crate::player::CallbackContext {
            shared,
            dsp_chain: &mut chain,
            final_noise_shaper: None,
            loudness_state: &loudness,
            channels: 2,
            resampler: &mut None,
            scratch: &mut scratch,
        },
    );
    output
}

pub(crate) fn write_wave(path: &std::path::Path, seconds: u32) {
    // Local 440 Hz PCM; library scans intentionally skip untagged clips under 30 seconds.
    let frames = 48_000_u32 * seconds;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&48_000_u32.to_le_bytes());
    bytes.extend_from_slice(&96_000_u32.to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(frames * 2).to_le_bytes());
    for index in 0..frames {
        let sample =
            ((f64::from(index) * 440.0 * std::f64::consts::TAU / 48_000.0).sin() * 8192.0) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

pub(crate) fn serve_http_once(
    status: u16,
    body: &'static str,
) -> (String, std::thread::JoinHandle<Vec<u8>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/fixture", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || respond_http(&listener, status, body));
    (endpoint, server)
}

pub(crate) fn respond_http(listener: &std::net::TcpListener, status: u16, body: &str) -> Vec<u8> {
    use std::io::{Read, Write};
    let (mut stream, _) = listener.accept().unwrap();
    let mut request = Vec::new();
    let mut buffer = [0_u8; 4096];
    let body_start = loop {
        let count = stream.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "incomplete HTTP fixture request");
        request.extend_from_slice(&buffer[..count]);
        if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8_lossy(&request[..body_start]);
    let content_length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    while request.len() < body_start + content_length {
        let count = stream.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "incomplete HTTP fixture body");
        request.extend_from_slice(&buffer[..count]);
    }
    let response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).unwrap();
    request
}

pub(crate) fn playback_test_state(name: &str) -> (std::sync::Arc<AppState>, std::path::PathBuf) {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp_dir = std::env::temp_dir().join(format!(
        "audio-player-playback-{name}-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let data = test_app_state_for_analysis(&temp_dir, 1, 1);
    (data, temp_dir)
}
