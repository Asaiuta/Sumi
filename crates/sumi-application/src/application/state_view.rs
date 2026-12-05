//! Helpers that translate `AudioPlayer` + `AppDatabase` state into the response
//! snapshots shared by executable adapters.
//!
//! Handlers should capture raw player state with [`capture_player_state`] while the
//! player mutex is held, then call [`enrich_player_state`] after that lock drops.

use std::sync::atomic::Ordering;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;

use crate::app_database::{AppDatabase, PlaybackRuntimeSnapshot};
use crate::config::{normalization_mode_to_string, NormalizationMode};
use crate::player::{
    AudioPlayer, OutputInfo, PlayerState, PreloadClaimPhase, RepeatMode, SharedState, ShuffleMode,
};

use super::state::AppState;

#[derive(Clone, Debug, serde::Serialize)]
pub struct PlaybackSnapshot {
    pub heartbeat: bool,
    pub fm: Option<super::ncm::radio::FmOptions>,
    pub is_playing: bool,
    pub is_paused: bool,
    pub is_loading: bool,
    /// Track identity is omitted during the realtime gapless swap/application publication window.
    pub track_identity_pending: bool,
    pub duration: f64,
    pub current_time: f64,
    pub speed: super::playback::SpeedSnapshot,
    pub seek_revision: u64,
    pub ab_loop: super::playback::AbLoopSnapshot,
    pub sleep_timer: super::playback::SleepTimerSnapshot,
    pub file_path: Option<String>,
    pub media_id: Option<String>,
    pub track_id: Option<crate::TrackId>,
    pub provider_metadata: Option<crate::track_metadata::ProviderTrackMetadata>,
    pub track_display: crate::application::catalog::TrackDisplay,
    pub stream_quality: Option<crate::stream_quality::StreamQuality>,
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

#[derive(Clone, Debug)]
pub(crate) struct RawPlaybackSnapshot {
    pub is_playing: bool,
    pub is_paused: bool,
    pub is_loading: bool,
    pub track_identity_pending: bool,
    pub duration: f64,
    pub current_time: f64,
    pub speed: super::playback::SpeedSnapshot,
    pub seek_revision: u64,
    pub ab_loop: super::playback::AbLoopSnapshot,
    pub file_path: Option<String>,
    pub current_queue_entry_id: Option<i64>,
    pub volume: f32,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
    pub output: Option<OutputInfo>,
    pub eq_type: String,
    pub dither_enabled: bool,
    pub replaygain_enabled: bool,
    pub loudness_enabled: bool,
    pub loudness_mode: String,
    pub target_lufs: f64,
    pub preamp_db: f64,
    pub rg_track_gain: Option<f64>,
    pub rg_album_gain: Option<f64>,
    pub rg_track_peak: Option<f64>,
    pub rg_album_peak: Option<f64>,
    pub saturation_enabled: bool,
    pub saturation_drive: f64,
    pub saturation_mix: f64,
    pub crossfeed_enabled: bool,
    pub crossfeed_mix: f64,
    pub dynamic_loudness_enabled: bool,
    pub dynamic_loudness_strength: f64,
    pub dynamic_loudness_factor: f64,
    pub output_bits: u32,
    pub noise_shaper_curve: String,
    pub target_samplerate: Option<u32>,
    pub resample_quality: String,
    pub preemptive_resample: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub has_cover_art: bool,
    pub repeat_mode: RepeatMode,
    pub shuffle_mode: ShuffleMode,
}

pub(crate) fn capture_player_state(player: &AudioPlayer) -> RawPlaybackSnapshot {
    let shared = player.shared_state();
    let identity_pending_before = track_identity_transition_pending(&shared);
    let state = player.get_state();

    // Get real values from SharedState
    let volume = shared.volume() as f32;
    let device_id = shared.device_id.load(std::sync::atomic::Ordering::Relaxed);
    let identity = shared.track_identity();
    let file_path = identity.path().map(str::to_owned);
    let eq_type = shared.dsp.eq_type.read().as_str().to_owned();
    let output = shared.output.read().clone();

    // Get track metadata
    let metadata = &identity.metadata;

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

    let mut snapshot = RawPlaybackSnapshot {
        is_playing: state == PlayerState::Playing,
        is_paused: state == PlayerState::Paused,
        is_loading: shared
            .loading
            .is_loading
            .load(std::sync::atomic::Ordering::Relaxed),
        track_identity_pending: false,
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
        file_path,
        current_queue_entry_id: shared.current_queue_entry_id(),
        volume,
        device_id: if device_id >= 0 {
            Some(device_id as usize)
        } else {
            None
        },
        exclusive_mode: player.settings().exclusive_mode,
        output,
        eq_type,
        dither_enabled: player.settings().dither.enabled,
        replaygain_enabled,
        loudness_enabled: player.settings().loudness.enabled,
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
        repeat_mode: shared.repeat_mode(),
        shuffle_mode: shared.shuffle_mode(),
    };
    let identity_pending_after = track_identity_transition_pending(&shared);
    if identity_pending_before || identity_pending_after {
        suppress_track_identity(&mut snapshot);
    }
    snapshot
}

fn track_identity_transition_pending(shared: &SharedState) -> bool {
    shared.gapless_identity_publication_pending()
        || matches!(
            shared.preload_claim_snapshot().1,
            PreloadClaimPhase::ClaimedNatural
                | PreloadClaimPhase::ClaimedManual
                | PreloadClaimPhase::SwappedNatural
                | PreloadClaimPhase::SwappedManual
                | PreloadClaimPhase::InstalledNatural
                | PreloadClaimPhase::InstalledManual
        )
}

fn suppress_track_identity(snapshot: &mut RawPlaybackSnapshot) {
    snapshot.track_identity_pending = true;
    snapshot.file_path = None;
    snapshot.current_queue_entry_id = None;
    snapshot.title = None;
    snapshot.artist = None;
    snapshot.album = None;
    snapshot.track_number = None;
    snapshot.disc_number = None;
    snapshot.genre = None;
    snapshot.year = None;
    snapshot.has_cover_art = false;
}

pub(crate) fn playback_runtime_snapshot(raw: &RawPlaybackSnapshot) -> PlaybackRuntimeSnapshot {
    PlaybackRuntimeSnapshot {
        position_secs: Some(raw.current_time),
        duration_secs: Some(raw.duration),
        volume: Some(raw.volume),
        device_id: raw.device_id,
        exclusive_mode: raw.exclusive_mode,
    }
}

pub(crate) fn build_runtime_snapshot(player: &AudioPlayer) -> PlaybackRuntimeSnapshot {
    playback_runtime_snapshot(&capture_player_state(player))
}

pub(crate) fn enrich_player_state(app: &AppState, raw: RawPlaybackSnapshot) -> PlaybackSnapshot {
    let media_id = raw
        .file_path
        .as_deref()
        .map(crate::app_database::media_id_for_path);
    let mut state = PlaybackSnapshot {
        heartbeat: app.playback.heartbeat_user.load(Ordering::Acquire) != 0,
        fm: app.playback.radio.options(),
        is_playing: raw.is_playing,
        is_paused: raw.is_paused,
        is_loading: raw.is_loading,
        track_identity_pending: raw.track_identity_pending,
        duration: raw.duration,
        current_time: raw.current_time,
        speed: raw.speed,
        seek_revision: raw.seek_revision,
        ab_loop: raw.ab_loop,
        sleep_timer: app.playback.sleep_timer.snapshot(),
        file_path: raw.file_path,
        media_id,
        track_id: None,
        provider_metadata: None,
        track_display: Default::default(),
        stream_quality: None,
        current_queue_entry_id: raw.current_queue_entry_id,
        ncm_source_page_url: None,
        volume: raw.volume,
        device_id: raw.device_id,
        exclusive_mode: raw.exclusive_mode,
        output: raw.output,
        eq_type: raw.eq_type,
        dither_enabled: raw.dither_enabled,
        replaygain_enabled: raw.replaygain_enabled,
        loudness_enabled: raw.loudness_enabled,
        loudness_mode: raw.loudness_mode,
        target_lufs: raw.target_lufs,
        preamp_db: raw.preamp_db,
        rg_track_gain: raw.rg_track_gain,
        rg_album_gain: raw.rg_album_gain,
        rg_track_peak: raw.rg_track_peak,
        rg_album_peak: raw.rg_album_peak,
        saturation_enabled: raw.saturation_enabled,
        saturation_drive: raw.saturation_drive,
        saturation_mix: raw.saturation_mix,
        crossfeed_enabled: raw.crossfeed_enabled,
        crossfeed_mix: raw.crossfeed_mix,
        dynamic_loudness_enabled: raw.dynamic_loudness_enabled,
        dynamic_loudness_strength: raw.dynamic_loudness_strength,
        dynamic_loudness_factor: raw.dynamic_loudness_factor,
        output_bits: raw.output_bits,
        noise_shaper_curve: raw.noise_shaper_curve,
        target_samplerate: raw.target_samplerate,
        resample_quality: raw.resample_quality,
        preemptive_resample: raw.preemptive_resample,
        title: raw.title,
        artist: raw.artist,
        album: raw.album,
        track_number: raw.track_number,
        disc_number: raw.disc_number,
        genre: raw.genre,
        year: raw.year,
        has_cover_art: raw.has_cover_art,
        external_artwork_url: None,
        repeat_mode: raw.repeat_mode,
        shuffle_mode: raw.shuffle_mode,
    };
    enrich_state_from_media_database(&app.app_db, &mut state);
    enrich_state_from_queue_entry(&app.app_db, &mut state);
    if let Some((track, path)) = state.track_id.zip(state.file_path.as_deref()) {
        state.stream_quality = app.online.stream_qualities.lock().get(track, path);
    }
    state
}

fn queue_entry_track_id_for_path(
    path: &str,
    entry_path: &str,
    entry_track_id: Option<crate::TrackId>,
    path_track_id: Option<crate::TrackId>,
) -> Option<crate::TrackId> {
    let same_path = crate::app_database::media_id_for_path(path)
        == crate::app_database::media_id_for_path(entry_path);

    match (same_path, entry_track_id, path_track_id) {
        (true, Some(entry_track), Some(path_track)) if entry_track != path_track => None,
        (true, Some(entry_track), _) => Some(entry_track),
        (true, None, path_track) => path_track,
        // A refreshed signed URL changes the path identity, but the online
        // mapping for the captured URL can still prove this is the same track.
        (false, Some(entry_track), Some(path_track)) if entry_track == path_track => {
            Some(entry_track)
        }
        _ => None,
    }
}

fn enrich_state_from_queue_entry(app_db: &AppDatabase, state: &mut PlaybackSnapshot) {
    let (Some(entry_id), Some(path)) = (state.current_queue_entry_id, state.file_path.as_deref())
    else {
        return;
    };
    let entry = match app_db.queue_entry_by_id("active", entry_id) {
        Ok(Some(entry)) => entry,
        Ok(None) => return,
        Err(error) => {
            log::warn!("Could not enrich playback state from queue entry {entry_id}: {error}");
            return;
        }
    };
    let Some(track_id) = entry.source.path().and_then(|source_path| {
        queue_entry_track_id_for_path(path, source_path, entry.track_id(), state.track_id)
    }) else {
        return;
    };

    state.track_id = Some(track_id);
    if let Some(online) = entry
        .source
        .online()
        .filter(|online| online.track_id == track_id)
    {
        state.track_display = online.display.clone();
    }
    state.provider_metadata = entry
        .source
        .online()
        .map(|online| online.metadata.clone())
        .or_else(|| {
            Some(crate::track_metadata::ProviderTrackMetadata::for_track(
                track_id,
            ))
        });
    state.external_artwork_url = entry
        .external_artwork_url
        .or_else(|| state.external_artwork_url.take());
}

fn enrich_state_from_media_database(app_db: &AppDatabase, state: &mut PlaybackSnapshot) {
    let Some(path) = state.file_path.as_deref() else {
        return;
    };

    let item = match app_db.media_metadata_for_path(path) {
        Ok(Some(item)) => item,
        Ok(None) => return,
        Err(error) => {
            log::warn!("Could not enrich playback state from media metadata '{path}': {error}");
            return;
        }
    };
    let is_cue_track = path.contains(crate::cue_sheet::VIRTUAL_SOURCE_MARKER)
        && match app_db.cue_playback_source(path) {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(error) => {
                log::warn!("Could not read CUE mapping for playback path '{path}': {error}");
                false
            }
        };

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

    match app_db.online_track_source_for_path(path) {
        Ok(Some(source)) => {
            state.track_id = Some(source.track_id);
            state.ncm_source_page_url = source.source_page_url;
        }
        Ok(None) => {}
        Err(error) => {
            log::warn!("Could not enrich playback state from online source '{path}': {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response_state_for_path(path: &str) -> PlaybackSnapshot {
        PlaybackSnapshot {
            heartbeat: false,
            fm: None,
            is_playing: false,
            is_paused: false,
            is_loading: false,
            track_identity_pending: false,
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
            track_display: Default::default(),
            stream_quality: None,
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

    fn append_online_queue_entry(
        db: &AppDatabase,
        source_path: &str,
        track_id: crate::TrackId,
        artwork_url: Option<&str>,
    ) -> i64 {
        let provider_metadata = crate::track_metadata::ProviderTrackMetadata::for_track(track_id);
        db.append_queue_entry_with_source(
            "active",
            &crate::app_database::QueueEntryInput::resolved_online(
                source_path.to_string(),
                crate::app_database::OnlineQueueTrack {
                    track_id,
                    user_id: None,
                    provider_metadata,
                    display: Default::default(),
                    title: "Fixture Song".into(),
                    artist: "Fixture Artist".into(),
                    album: "Fixture Album".into(),
                    duration_secs: 1.0,
                    artwork_url: artwork_url.map(str::to_owned),
                },
            ),
        )
        .unwrap();
        db.list_queue_entries("active").unwrap()[0].entry_id
    }

    #[test]
    fn gapless_identity_is_hidden_during_withdrawn_phase_publication() {
        let player =
            AudioPlayer::new(crate::config::EngineSettings::application_defaults()).unwrap();
        let shared = player.shared_state();
        shared.test_track_identity().file_path = Some("D:/music/old-track.flac".into());
        shared.test_track_identity().current_path = Some("D:/music/old-track.flac".into());
        shared.test_track_identity().metadata.title = Some("Old title".into());
        shared.sample_rate.store(48_000, Ordering::Relaxed);
        shared.total_frames.store(96_000, Ordering::Release);
        shared.set_current_queue_entry_id(Some(41));
        let generation = shared
            .begin_preload("D:/music/new-track.flac".into(), Some(42))
            .unwrap();
        assert!(shared.publish_pending_preload_owner(generation));
        assert_eq!(shared.claim_preload_for_activation(generation), Some(false));
        assert!(shared.mark_preload_swapped(generation, false));
        assert_eq!(shared.mark_preload_installed(generation), Some(false));
        shared.publish_gapless_owner_receipt();
        let mut metadata = shared.track_identity().metadata.clone();
        metadata.title = Some("New title".into());
        *shared.pending_metadata.write() = Some(metadata);

        let (partial_send, partial_ready) = std::sync::mpsc::channel();
        let (finish_send, finish_publication) = std::sync::mpsc::channel();
        let writer_shared = Arc::clone(&shared);
        let writer = std::thread::spawn(move || {
            let load_generation = writer_shared
                .loading
                .load_generation
                .load(Ordering::Acquire);
            let crate::player::GaplessTrackPublicationAttempt::Published(mut publication) =
                writer_shared.publish_gapless_track_identity(load_generation, generation, None)
            else {
                panic!("installed transition should be publishable");
            };
            partial_send.send(()).unwrap();
            finish_publication.recv().unwrap();

            publication.complete();
        });

        partial_ready
            .recv_timeout(Duration::from_secs(2))
            .expect("writer should pause before completing application publication");
        let during = capture_player_state(&player);
        assert!(during.track_identity_pending);
        assert!(during.file_path.is_none());
        assert!(during.current_queue_entry_id.is_none());
        assert!(during.title.is_none());
        assert!(shared.gapless_swap_pending());
        assert_eq!(shared.gapless_swap_generation(), Some(generation));

        finish_send.send(()).unwrap();
        writer.join().expect("identity publication should finish");
        let after = capture_player_state(&player);
        assert!(!after.track_identity_pending);
        assert_eq!(after.file_path.as_deref(), Some("D:/music/new-track.flac"));
        assert_eq!(after.current_queue_entry_id, Some(42));
        assert_eq!(after.title.as_deref(), Some("New title"));
    }

    #[test]
    fn queue_enrichment_rejects_a_mismatched_path_and_provider_id() {
        let db = AppDatabase::in_memory().unwrap();
        let current_path = "https://media.example.test/current.mp3?token=old";
        let current_track = crate::TrackId::Ncm(101);
        let entry_track = crate::TrackId::Ncm(202);
        let source_page = "https://music.163.com/song?id=101";
        db.record_online_track_source(current_path, current_track, Some(source_page))
            .unwrap();
        let entry_id = append_online_queue_entry(
            &db,
            "https://media.example.test/other.mp3?token=other",
            entry_track,
            Some("https://p1.music.126.net/wrong-cover.jpg"),
        );
        let mut state = response_state_for_path(current_path);
        state.current_queue_entry_id = Some(entry_id);

        enrich_state_from_media_database(&db, &mut state);
        enrich_state_from_queue_entry(&db, &mut state);

        assert_eq!(state.track_id, Some(current_track));
        assert_eq!(state.provider_metadata, None);
        assert_eq!(state.ncm_source_page_url.as_deref(), Some(source_page));
        assert_eq!(state.external_artwork_url, None);
    }

    #[test]
    fn queue_enrichment_accepts_a_refreshed_signed_url_for_the_same_track() {
        let db = AppDatabase::in_memory().unwrap();
        let captured_path = "https://media.example.test/song.mp3?token=expired";
        let refreshed_path = "https://media.example.test/song.mp3?token=fresh";
        let track_id = crate::TrackId::Ncm(303);
        let source_page = "https://music.163.com/song?id=303";
        db.record_online_track_source(captured_path, track_id, Some(source_page))
            .unwrap();
        let entry_id = append_online_queue_entry(&db, refreshed_path, track_id, None);
        let mut state = response_state_for_path(captured_path);
        state.current_queue_entry_id = Some(entry_id);

        enrich_state_from_media_database(&db, &mut state);
        enrich_state_from_queue_entry(&db, &mut state);

        assert_eq!(state.track_id, Some(track_id));
        assert_eq!(
            state.provider_metadata,
            Some(crate::track_metadata::ProviderTrackMetadata::for_track(
                track_id
            ))
        );
        assert_eq!(state.ncm_source_page_url.as_deref(), Some(source_page));
    }

    #[test]
    fn queue_enrichment_projects_artwork_url_for_the_matching_playback_entry() {
        let db = AppDatabase::in_memory().unwrap();
        let path = "https://media.example.test/song.mp3?token=current";
        let artwork_url = "https://p1.music.126.net/song-cover.jpg";
        let track_id = crate::TrackId::Ncm(404);
        db.record_online_track_source(path, track_id, None).unwrap();
        let entry_id = append_online_queue_entry(&db, path, track_id, Some(artwork_url));
        let mut state = response_state_for_path(path);
        state.current_queue_entry_id = Some(entry_id);

        enrich_state_from_queue_entry(&db, &mut state);

        assert_eq!(state.track_id, Some(track_id));
        assert_eq!(state.external_artwork_url.as_deref(), Some(artwork_url));
    }

    #[test]
    fn queue_identity_keeps_cue_virtual_tracks_distinct() {
        let physical_path = "D:/music/disc.flac";
        let cue_track_one = crate::cue_sheet::virtual_source_path(physical_path, "fixture", 1);
        let cue_track_two = crate::cue_sheet::virtual_source_path(physical_path, "fixture", 2);
        let track_id = crate::TrackId::Ncm(404);

        assert_eq!(
            queue_entry_track_id_for_path(&cue_track_one, &cue_track_one, Some(track_id), None),
            Some(track_id)
        );
        assert_eq!(
            queue_entry_track_id_for_path(&cue_track_one, &cue_track_two, Some(track_id), None),
            None
        );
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

        let mut state = response_state_for_path(path);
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
        let metadata = crate::track_metadata::ProviderTrackMetadata::Kugou {
            album_audio_id: Some("audio-1".into()),
            album_id: Some("album-1".into()),
            quality_hashes: vec![crate::track_metadata::KugouQualityHash {
                quality: crate::track_metadata::KugouQuality::Flac,
                hash: [7; 16],
            }],
        };
        db.append_queue_entry_with_source(
            "active",
            &crate::app_database::QueueEntryInput::resolved_online(
                "https://provider.example.test/song",
                crate::app_database::OnlineQueueTrack {
                    track_id,
                    user_id: None,
                    provider_metadata: metadata.clone(),
                    display: Default::default(),
                    title: "Fixture Song".into(),
                    artist: "Fixture Artist".into(),
                    album: "Fixture Album".into(),
                    duration_secs: 1.0,
                    artwork_url: None,
                },
            ),
        )
        .unwrap();
        let entry_id = db.list_queue_entries("active").unwrap()[0].entry_id;
        let mut state = response_state_for_path("https://provider.example.test/song");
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
            assert!(!capture_player_state(&player).replaygain_enabled);
        }

        for mode in [
            NormalizationMode::ReplayGainTrack,
            NormalizationMode::ReplayGainAlbum,
        ] {
            player.set_normalization_mode(mode);
            assert!(capture_player_state(&player).replaygain_enabled);
        }
    }
}
