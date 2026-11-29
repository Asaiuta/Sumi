//! Helpers that translate `AudioPlayer` + `AppDatabase` state into the response
//! snapshots shared by executable adapters, plus the small "apply persisted settings to
//! player" and "restore in-memory state from db at startup" bridges.
//!
//! Handlers should capture raw player state with [`get_player_state`] while the
//! player mutex is held, then call [`enrich_player_state`] after that lock drops.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use crate::app_database::{AppDatabase, PlaybackRuntimeSnapshot};
use crate::config::{normalization_mode_to_string, NormalizationMode};
use crate::player::{AudioPlayer, OutputInfo, PlayerState, RepeatMode, ShuffleMode};

use super::state::AppState;

#[derive(Clone, Debug, serde::Serialize)]
pub struct PlaybackSnapshot {
    pub heartbeat: bool,
    pub fm: Option<super::ncm::radio::FmOptions>,
    pub is_playing: bool,
    pub is_paused: bool,
    pub is_loading: bool,
    pub duration: f64,
    pub current_time: f64,
    pub speed: super::playback::SpeedSnapshot,
    pub seek_revision: u64,
    pub ab_loop: super::playback::AbLoopSnapshot,
    pub sleep_timer: super::playback::SleepTimerSnapshot,
    pub file_path: Option<String>,
    pub media_id: Option<String>,
    pub track_id: Option<crate::TrackId>,
    pub provider_metadata: Option<super::catalog::ProviderTrackMetadata>,
    pub current_queue_entry_id: Option<i64>,
    pub ncm_source_page_url: Option<String>,
    pub volume: f32,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
    /// Accepted output stream; retained while paused or stopped with a warm stream.
    pub output: Option<OutputInfo>,
    pub eq_type: String,
    pub dither_enabled: bool,
    /// Compatibility read field derived from `NormalizationMode`; it has no
    /// independent runtime owner.
    pub replaygain_enabled: bool,
    pub loudness_enabled: bool,
    // Loudness normalization extended fields
    pub loudness_mode: String,
    pub target_lufs: f64,
    pub preamp_db: f64,
    // ReplayGain fields
    pub rg_track_gain: Option<f64>,
    pub rg_album_gain: Option<f64>,
    pub rg_track_peak: Option<f64>,
    pub rg_album_peak: Option<f64>,
    // Saturation fields
    pub saturation_enabled: bool,
    pub saturation_drive: f64,
    pub saturation_mix: f64,
    // Crossfeed fields
    pub crossfeed_enabled: bool,
    pub crossfeed_mix: f64,
    // Dynamic Loudness fields
    pub dynamic_loudness_enabled: bool,
    pub dynamic_loudness_strength: f64,
    pub dynamic_loudness_factor: f64,
    // Noise shaper fields
    pub output_bits: u32,
    pub noise_shaper_curve: String,
    // Resampling fields
    pub target_samplerate: Option<u32>,
    pub resample_quality: String,
    pub preemptive_resample: bool,
    // Track metadata
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
    pub repeat_mode: RepeatMode,
    pub shuffle_mode: ShuffleMode,
}

pub(crate) fn get_player_state(player: &AudioPlayer) -> PlaybackSnapshot {
    let shared = player.shared_state();
    let state = player.get_state();

    // Get real values from SharedState
    let volume = shared.volume.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1_000_000.0;
    let device_id = shared.device_id.load(std::sync::atomic::Ordering::Relaxed);
    let file_path = shared
        .current_track_path
        .read()
        .clone()
        .or_else(|| shared.file_path.read().clone());
    let media_id = file_path
        .as_deref()
        .map(crate::app_database::media_id_for_path);
    let eq_type = shared.dsp.eq_type.read().clone();
    let output = shared.output.read().clone();

    // Get track metadata
    let metadata = shared.track_metadata.read();

    // Get loudness normalization info
    let loudness_info = player.get_loudness_info();
    let normalization_mode = player.get_normalization_mode();
    let loudness_mode = normalization_mode_to_string(normalization_mode);
    let replaygain_enabled = matches!(
        normalization_mode,
        NormalizationMode::ReplayGainTrack | NormalizationMode::ReplayGainAlbum
    );

    // Get saturation info
    let saturation_info = player.get_saturation_info();

    // Get crossfeed info
    let crossfeed_info = player.get_crossfeed_info();

    // Get noise shaper info
    let noise_shaper_curve = player.get_noise_shaper_curve();

    PlaybackSnapshot {
        heartbeat: false,
        fm: None,
        is_playing: state == PlayerState::Playing,
        is_paused: state == PlayerState::Paused,
        is_loading: shared
            .loading
            .is_loading
            .load(std::sync::atomic::Ordering::Relaxed),
        duration: shared.duration_secs(),
        current_time: shared.current_time_secs(),
        speed: super::playback::SpeedSnapshot {
            desired: shared.stretch.desired(),
            effective: shared.stretch.effective(),
            effective_rate: shared.stretch.rate(),
            failed: shared.stretch.failed(),
        },
        seek_revision: shared.diagnostics.seek_revision.load(Ordering::Acquire),
        ab_loop: player.ab_loop_snapshot(),
        sleep_timer: Default::default(),
        file_path,
        media_id,
        track_id: None,
        provider_metadata: None,
        current_queue_entry_id: shared.current_queue_entry_id(),
        ncm_source_page_url: None,
        volume,
        device_id: if device_id >= 0 {
            Some(device_id as usize)
        } else {
            None
        },
        exclusive_mode: player.exclusive_mode,
        output,
        eq_type,
        dither_enabled: player.dither_enabled,
        replaygain_enabled,
        loudness_enabled: player.loudness_enabled,
        // Loudness normalization extended fields
        loudness_mode,
        target_lufs: player.get_target_lufs(),
        preamp_db: loudness_info.preamp_db,
        // ReplayGain fields
        rg_track_gain: metadata.rg_track_gain,
        rg_album_gain: metadata.rg_album_gain,
        rg_track_peak: metadata.rg_track_peak,
        rg_album_peak: metadata.rg_album_peak,
        // Saturation fields
        saturation_enabled: saturation_info.enabled,
        saturation_drive: saturation_info.drive,
        saturation_mix: saturation_info.mix,
        // Crossfeed fields
        crossfeed_enabled: crossfeed_info.enabled,
        crossfeed_mix: crossfeed_info.mix,
        // Dynamic Loudness fields
        dynamic_loudness_enabled: player.is_dynamic_loudness_enabled(),
        dynamic_loudness_strength: player.get_dynamic_loudness_strength(),
        dynamic_loudness_factor: player.get_dynamic_loudness_factor(),
        // Noise shaper fields
        output_bits: player.get_output_bits(),
        noise_shaper_curve,
        // Resampling fields
        target_samplerate: player.get_target_sample_rate(),
        resample_quality: player.get_resample_quality(),
        preemptive_resample: player.get_preemptive_resample(),
        // Track metadata
        title: metadata.title.clone(),
        artist: metadata.artist.clone(),
        album: metadata.album.clone(),
        track_number: metadata.track_number,
        disc_number: metadata.disc_number,
        genre: metadata.genre.clone(),
        year: metadata.year,
        has_cover_art: metadata.cover_art.is_some(),
        external_artwork_url: None,
        repeat_mode: shared.repeat_mode(),
        shuffle_mode: shared.shuffle_mode(),
    }
}

pub(crate) fn enrich_player_state(app: &AppState, mut state: PlaybackSnapshot) -> PlaybackSnapshot {
    state.fm = app.online.radio.options();
    state.heartbeat = app.playback.heartbeat_user.load(Ordering::Acquire) != 0;
    state.sleep_timer = app.playback.sleep_timer.snapshot();
    enrich_state_from_media_database(&app.app_db, &mut state);
    enrich_state_from_queue_entry(&app.app_db, &mut state);
    state
}

fn enrich_state_from_queue_entry(app_db: &AppDatabase, state: &mut PlaybackSnapshot) {
    let Some(entry_id) = state.current_queue_entry_id else {
        return;
    };
    let Ok(Some(entry)) = app_db.queue_entry_by_id("active", entry_id) else {
        return;
    };
    let Some(track_id) = entry.track_id.or(state.track_id) else {
        return;
    };

    state.track_id = Some(track_id);
    state.provider_metadata = entry
        .provider_metadata_json
        .as_deref()
        .and_then(|metadata| {
            serde_json::from_str::<super::catalog::ProviderTrackMetadata>(metadata).ok()
        })
        .filter(|metadata| metadata.matches_track(track_id))
        .or_else(|| Some(super::catalog::ProviderTrackMetadata::for_track(track_id)));
}

fn enrich_state_from_media_database(app_db: &AppDatabase, state: &mut PlaybackSnapshot) {
    let Some(path) = state.file_path.as_deref() else {
        return;
    };

    let Ok(Some(item)) = app_db.media_metadata_for_path(path) else {
        return;
    };
    let is_cue_track = path.contains(crate::cue_sheet::VIRTUAL_SOURCE_MARKER)
        && app_db.cue_playback_source(path).ok().flatten().is_some();

    if state.media_id.is_none() {
        state.media_id = Some(item.media_id);
    }
    if is_cue_track {
        state.title = item.title;
        state.artist = item.artist;
        state.album = item.album;
        state.track_number = item.track_number;
        if state.duration <= 0.0 {
            state.duration = item.duration_secs.unwrap_or_default();
        }
        state.has_cover_art = item.has_cover_art;
        state.external_artwork_url = item.external_artwork_url;
        return;
    }
    if state
        .title
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        state.title = item.title;
    }
    if state
        .artist
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        state.artist = item.artist;
    }
    if state
        .album
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        state.album = item.album;
    }
    if state.duration <= 0.0 {
        if let Some(duration) = item.duration_secs {
            state.duration = duration;
        }
    }
    state.has_cover_art = state.has_cover_art || item.has_cover_art;
    if state.external_artwork_url.is_none() {
        state.external_artwork_url = item.external_artwork_url;
    }

    if let Ok(Some(source)) = app_db.online_track_source_for_path(path) {
        state.track_id = Some(source.track_id);
        state.ncm_source_page_url = source.source_page_url;
    }
}

pub(crate) fn build_runtime_snapshot(player: &AudioPlayer) -> PlaybackRuntimeSnapshot {
    let shared = player.shared_state();
    let volume = shared.volume.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1_000_000.0;
    let device_id = shared.device_id.load(std::sync::atomic::Ordering::Relaxed);

    PlaybackRuntimeSnapshot {
        position_secs: Some(shared.current_time_secs()),
        duration_secs: Some(shared.duration_secs()),
        volume: Some(volume),
        device_id: if device_id >= 0 {
            Some(device_id as usize)
        } else {
            None
        },
        exclusive_mode: player.exclusive_mode,
    }
}

pub(crate) fn restore_domain_state(state: &Arc<AppState>) {
    let restored = (|| {
        let user = state.app_db.active_ncm_account()?.map(|a| a.user_id as u64);
        state.app_db.reconcile_online_queue_account(user)?;
        state.app_db.heartbeat_user()
    })();
    match restored {
        Ok(user) => state
            .playback
            .heartbeat_user
            .store(user.unwrap_or(0), Ordering::Release),
        Err(error) => log::error!("Cannot restore online queue ownership: {error}"),
    }
    match state.app_db.latest_open_playback_session() {
        Ok(Some(session)) => {
            *state.playback.active_session_id.lock() = Some(session.session_id);
            log::info!(
                "Recovered active playback session {} for '{}'",
                session.session_id,
                session.source_path
            );
        }
        Ok(None) => {}
        Err(e) => log::warn!("Failed to restore active playback session: {}", e),
    }

    match state
        .app_db
        .recent_analysis_tasks(state.analysis.scan_task_max_entries)
    {
        Ok(tasks) => {
            let mut memory_tasks = state.analysis.scan_tasks.lock();
            for task in tasks {
                match super::analysis::tasks::TaskRecord::try_from(task) {
                    Ok(record) => {
                        memory_tasks.insert(record.task_id, record);
                    }
                    Err(error) => log::warn!("Cannot restore analysis task: {error}"),
                }
            }
            if !memory_tasks.is_empty() {
                log::info!(
                    "Recovered {} persisted analysis task records",
                    memory_tasks.len()
                );
            }
        }
        Err(e) => log::warn!("Failed to restore persisted analysis tasks: {}", e),
    }
}

pub(crate) fn record_webdav_probe(data: &AppState, latency: Duration, success: bool) {
    let latency_ms = latency.as_millis().min(u128::from(u64::MAX)) as u64;
    data.analysis
        .webdav_last_latency_ms
        .store(latency_ms, Ordering::Relaxed);
    data.analysis
        .webdav_max_latency_ms
        .fetch_max(latency_ms, Ordering::Relaxed);
    data.analysis
        .webdav_request_count
        .fetch_add(1, Ordering::Relaxed);
    if !success {
        data.analysis
            .webdav_error_count
            .fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_state_for_path(path: &str) -> PlaybackSnapshot {
        PlaybackSnapshot {
            heartbeat: false,
            fm: None,
            is_playing: false,
            is_paused: false,
            is_loading: false,
            duration: 0.0,
            current_time: 0.0,
            speed: Default::default(),
            seek_revision: 0,
            ab_loop: Default::default(),
            sleep_timer: Default::default(),
            file_path: Some(path.to_string()),
            media_id: None,
            track_id: None,
            provider_metadata: None,
            current_queue_entry_id: None,
            ncm_source_page_url: None,
            volume: 1.0,
            device_id: None,
            exclusive_mode: false,
            output: None,
            eq_type: "IIR".to_string(),
            dither_enabled: false,
            replaygain_enabled: false,
            loudness_enabled: false,
            loudness_mode: "track".to_string(),
            target_lufs: -14.0,
            preamp_db: 0.0,
            rg_track_gain: None,
            rg_album_gain: None,
            rg_track_peak: None,
            rg_album_peak: None,
            saturation_enabled: false,
            saturation_drive: 0.0,
            saturation_mix: 0.0,
            crossfeed_enabled: false,
            crossfeed_mix: 0.0,
            dynamic_loudness_enabled: false,
            dynamic_loudness_strength: 0.0,
            dynamic_loudness_factor: 1.0,
            output_bits: 24,
            noise_shaper_curve: "Lipshitz5".to_string(),
            target_samplerate: None,
            resample_quality: "standard".to_string(),
            preemptive_resample: false,
            title: None,
            artist: None,
            album: None,
            track_number: None,
            disc_number: None,
            genre: None,
            year: None,
            has_cover_art: false,
            external_artwork_url: None,
            repeat_mode: RepeatMode::Off,
            shuffle_mode: ShuffleMode::Off,
        }
    }

    #[test]
    fn enrich_player_state_adds_database_metadata_without_player_reference() {
        let db = AppDatabase::in_memory().unwrap();
        let path = "https://m701.music.126.net/song.mp3";
        db.record_external_media_metadata(
            path,
            Some("NCM Song"),
            Some("NCM Artist"),
            Some("NCM Album"),
            Some(187.0),
            Some("https://p1.music.126.net/cover.jpg"),
        )
        .unwrap();
        db.record_online_track_source(
            path,
            crate::TrackId::Ncm(12345),
            Some("https://music.163.com/#/song?id=12345"),
        )
        .unwrap();

        let mut state = raw_state_for_path(path);
        enrich_state_from_media_database(&db, &mut state);

        assert_eq!(state.title.as_deref(), Some("NCM Song"));
        assert_eq!(state.artist.as_deref(), Some("NCM Artist"));
        assert_eq!(state.album.as_deref(), Some("NCM Album"));
        assert_eq!(state.duration, 187.0);
        assert!(state.has_cover_art || state.external_artwork_url.is_some());
        assert_eq!(state.track_id, Some(crate::TrackId::Ncm(12345)));
        assert_eq!(
            state.ncm_source_page_url.as_deref(),
            Some("https://music.163.com/#/song?id=12345")
        );
    }

    #[test]
    fn playback_state_restores_provider_metadata_from_its_queue_entry() {
        let db = AppDatabase::in_memory().unwrap();
        let track_id = crate::TrackId::Kugou([1; 16]);
        let metadata = super::super::catalog::ProviderTrackMetadata::Kugou {
            album_audio_id: Some("audio-1".into()),
            album_id: Some("album-1".into()),
            quality_hashes: vec![super::super::catalog::KugouQualityHash {
                quality: super::super::catalog::KugouQuality::Flac,
                hash: [7; 16],
            }],
        };
        db.append_queue_entry_with_source(
            "active",
            &crate::app_database::QueueEntryInput {
                online: Some(crate::app_database::OnlineQueueTrack {
                    track_id,
                    user_id: None,
                    provider_metadata_json: Some(serde_json::to_string(&metadata).unwrap()),
                    title: "Fixture Song".into(),
                    artist: "Fixture Artist".into(),
                    album: "Fixture Album".into(),
                    duration_secs: 1.0,
                    artwork_url: None,
                }),
                source_path: "https://provider.example.test/song".into(),
                source_key: None,
                infer_source_key: false,
            },
        )
        .unwrap();
        let entry_id = db.list_queue_entries("active").unwrap()[0].entry_id;
        let mut state = raw_state_for_path("https://provider.example.test/song");
        state.current_queue_entry_id = Some(entry_id);

        enrich_state_from_queue_entry(&db, &mut state);

        assert_eq!(state.track_id, Some(track_id));
        assert_eq!(state.provider_metadata, Some(metadata));
    }

    #[test]
    fn replaygain_state_is_derived_from_normalization_mode() {
        let mut player =
            AudioPlayer::new(crate::config::EngineSettings::default()).expect("player");

        for mode in [
            NormalizationMode::Track,
            NormalizationMode::Album,
            NormalizationMode::Streaming,
        ] {
            player.set_normalization_mode(mode);
            assert!(!get_player_state(&player).replaygain_enabled);
        }

        for mode in [
            NormalizationMode::ReplayGainTrack,
            NormalizationMode::ReplayGainAlbum,
        ] {
            player.set_normalization_mode(mode);
            assert!(get_player_state(&player).replaygain_enabled);
        }
    }
}
