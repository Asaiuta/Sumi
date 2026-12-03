//! HWND-scoped system media session, owned and released by the foreground host.
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Media::{
        AutoRepeatModeChangeRequestedEventArgs, MediaPlaybackAutoRepeatMode, MediaPlaybackStatus,
        MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        ShuffleEnabledChangeRequestedEventArgs, SystemMediaTransportControls,
        SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsTimelineProperties,
    },
    Storage::Streams::{IRandomAccessStream, RandomAccessStreamReference},
    Win32::{
        Foundation::HWND,
        System::WinRT::{
            BSOS_DEFAULT, CreateRandomAccessStreamOverStream, ISystemMediaTransportControlsInterop,
        },
        UI::Shell::SHCreateMemStream,
    },
    core::HSTRING,
};

use super::{Message, native::Event};
use crate::{
    service_adapter::Artwork,
    service_adapter::state::{Playback, RepeatMode, ShuffleMode},
};

#[derive(PartialEq)]
struct RefreshKey {
    path: Option<String>,
    media: Option<String>,
    track: Option<sumi_application::TrackId>,
    title: String,
    artist: String,
    album: String,
    duration: u64,
    playing: bool,
    paused: bool,
    repeat: RepeatMode,
    shuffle: ShuffleMode,
    heartbeat: bool,
    artwork: u64,
}

impl RefreshKey {
    fn matches(&self, playback: &Playback, artwork: u64) -> bool {
        self.path == playback.file_path
            && self.media == playback.media_id
            && self.track == playback.track_id
            && self.title == playback.title
            && self.artist == playback.artist
            && self.album == playback.album
            && self.duration == playback.duration.to_bits()
            && self.playing == playback.playing
            && self.paused == playback.paused
            && self.repeat == playback.repeat
            && self.shuffle == playback.shuffle
            && self.heartbeat == playback.heartbeat
            && self.artwork == artwork
    }

    fn capture(playback: &Playback, artwork: u64) -> Self {
        Self {
            path: playback.file_path.clone(),
            media: playback.media_id.clone(),
            track: playback.track_id,
            title: playback.title.clone(),
            artist: playback.artist.clone(),
            album: playback.album.clone(),
            duration: playback.duration.to_bits(),
            playing: playback.playing,
            paused: playback.paused,
            repeat: playback.repeat,
            shuffle: playback.shuffle,
            heartbeat: playback.heartbeat,
            artwork,
        }
    }
}

/// Sample existing publications; paused sessions need no independent timer.
#[derive(Default)]
pub struct RefreshGate {
    key: Option<RefreshKey>,
    sent: Option<Instant>,
}
impl RefreshGate {
    pub fn due(&self, playback: &Playback, artwork: u64, now: Instant) -> bool {
        self.key
            .as_ref()
            .is_none_or(|key| !key.matches(playback, artwork))
            || (playback.playing
                && self.sent.is_none_or(|sent| {
                    now.saturating_duration_since(sent) >= Duration::from_secs(5)
                }))
    }
    pub fn sent(&mut self, playback: &Playback, artwork: u64, now: Instant) {
        self.key = Some(RefreshKey::capture(playback, artwork));
        self.sent = Some(now);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaAction {
    Play,
    Pause,
    Previous,
    Next,
    Seek(i64),
    Repeat(RepeatMode),
    Shuffle(bool),
}

impl MediaAction {
    pub fn action(self) -> crate::actions::Action {
        use crate::{actions::Action, shortcuts};
        match self {
            Self::Play => Action::Play,
            Self::Pause => Action::Pause,
            Self::Previous => Action::Shortcut(shortcuts::Action::Previous),
            Self::Next => Action::Shortcut(shortcuts::Action::Next),
            Self::Seek(ticks) => Action::SeekTo(ticks.max(0) as f64 / 10_000_000.),
            Self::Repeat(mode) => Action::SetRepeat(mode),
            Self::Shuffle(on) => Action::SetShuffle(if on {
                ShuffleMode::On
            } else {
                ShuffleMode::Off
            }),
        }
    }
}

fn button(button: SystemMediaTransportControlsButton) -> Option<MediaAction> {
    use SystemMediaTransportControlsButton as Button;
    match button {
        Button::Play => Some(MediaAction::Play),
        Button::Pause | Button::Stop => Some(MediaAction::Pause),
        Button::Previous => Some(MediaAction::Previous),
        Button::Next => Some(MediaAction::Next),
        _ => None,
    }
}

fn repeat(mode: MediaPlaybackAutoRepeatMode) -> RepeatMode {
    match mode {
        MediaPlaybackAutoRepeatMode::Track => RepeatMode::One,
        MediaPlaybackAutoRepeatMode::List => RepeatMode::All,
        _ => RepeatMode::Off,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaEvent {
    generation: u64,
    action: MediaAction,
}

impl MediaEvent {
    pub fn action(self, generation: u64, enabled: bool) -> Option<crate::actions::Action> {
        (enabled && self.generation == generation).then(|| self.action.action())
    }
}

fn send(sender: &async_channel::Sender<Message>, generation: u64, action: MediaAction) {
    if let Err(error) = sender.try_send(Message::Native(Event::Media(MediaEvent {
        generation,
        action,
    }))) {
        log::warn!("Cannot enqueue system media action: {error}");
    }
}

#[derive(PartialEq)]
struct Metadata {
    path: Option<String>,
    media: Option<String>,
    title: String,
    artist: String,
    album: String,
    artwork: Option<u64>,
}

fn current_artwork(playback: &Playback, art: &Artwork) -> bool {
    playback.media_id.is_some() && playback.media_id == art.media_id && !art.bytes.is_empty()
}

pub struct Smtc {
    pub generation: u64,
    controls: SystemMediaTransportControls,
    tokens: [Option<i64>; 4],
    enabled: bool,
    metadata: Option<Metadata>,
    status: Option<MediaPlaybackStatus>,
    modes: Option<(RepeatMode, ShuffleMode, bool)>,
}

impl Smtc {
    /// Caller has validated this HWND and is running on its COM-initialized thread.
    pub fn new(
        hwnd: HWND,
        sender: async_channel::Sender<Message>,
        generation: u64,
    ) -> Result<Self> {
        let interop = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()?;
        // SAFETY: the foreground NativeHost validates window lifetime/thread before calling.
        let controls = unsafe { interop.GetForWindow::<SystemMediaTransportControls>(hwnd)? };
        let mut this = Self {
            generation,
            controls,
            tokens: [None; 4],
            enabled: false,
            metadata: None,
            status: None,
            modes: None,
        };
        this.controls.SetIsEnabled(false)?;
        this.controls.SetIsPlayEnabled(true)?;
        this.controls.SetIsPauseEnabled(true)?;
        this.controls.SetIsStopEnabled(true)?;
        this.controls.SetIsNextEnabled(true)?;
        this.controls.SetIsPreviousEnabled(true)?;
        let buttons = sender.clone();
        this.tokens[0] = Some(this.controls.ButtonPressed(&TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_, args| {
            if let Some(args) = args.as_ref()
                && let Some(action) = button(args.Button()?)
            {
                send(&buttons, generation, action);
            }
            Ok(())
        }))?);
        let seek = sender.clone();
        this.tokens[1] = Some(this.controls.PlaybackPositionChangeRequested(
            &TypedEventHandler::<
                SystemMediaTransportControls,
                PlaybackPositionChangeRequestedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref() {
                    send(
                        &seek,
                        generation,
                        MediaAction::Seek(args.RequestedPlaybackPosition()?.Duration),
                    );
                }
                Ok(())
            }),
        )?);
        let shuffle = sender.clone();
        this.tokens[2] = Some(this.controls.ShuffleEnabledChangeRequested(
            &TypedEventHandler::<
                SystemMediaTransportControls,
                ShuffleEnabledChangeRequestedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref() {
                    send(
                        &shuffle,
                        generation,
                        MediaAction::Shuffle(args.RequestedShuffleEnabled()?),
                    );
                }
                Ok(())
            }),
        )?);
        this.tokens[3] = Some(this.controls.AutoRepeatModeChangeRequested(
            &TypedEventHandler::<
                SystemMediaTransportControls,
                AutoRepeatModeChangeRequestedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref() {
                    send(
                        &sender,
                        generation,
                        MediaAction::Repeat(repeat(args.RequestedAutoRepeatMode()?)),
                    );
                }
                Ok(())
            }),
        )?);
        Ok(this)
    }

    pub fn sync(&mut self, playback: &Playback, art: &Artwork) -> Result<()> {
        let has_art = current_artwork(playback, art);
        let metadata = Metadata {
            path: playback.file_path.clone(),
            media: playback.media_id.clone(),
            title: playback.title.clone(),
            artist: playback.artist.clone(),
            album: playback.album.clone(),
            artwork: has_art.then_some(art.revision),
        };
        if self.metadata.as_ref() != Some(&metadata) {
            let updater = self.controls.DisplayUpdater()?;
            updater.ClearAll()?;
            updater.SetType(MediaPlaybackType::Music)?;
            let music = updater.MusicProperties()?;
            music.SetTitle(&HSTRING::from(&metadata.title))?;
            music.SetArtist(&HSTRING::from(&metadata.artist))?;
            music.SetAlbumTitle(&HSTRING::from(&metadata.album))?;
            // Publish text and clear a previous thumbnail before processing new art.
            updater.Update()?;
            if has_art {
                let result = thumbnail(&art.bytes).and_then(|thumbnail| {
                    updater.SetThumbnail(&thumbnail)?;
                    updater.Update()?;
                    Ok(())
                });
                if let Err(error) = result {
                    log::warn!("Cannot publish system media artwork: {error:#}");
                }
            }
            self.metadata = Some(metadata);
        }
        let status = if playback.playing {
            MediaPlaybackStatus::Playing
        } else if playback.paused {
            MediaPlaybackStatus::Paused
        } else {
            MediaPlaybackStatus::Stopped
        };
        if self.status != Some(status) {
            self.controls.SetPlaybackStatus(status)?;
            self.status = Some(status);
        }
        let modes = (playback.repeat, playback.shuffle, playback.fm.is_some());
        if self.modes != Some(modes) {
            self.controls.SetIsPreviousEnabled(!modes.2)?;
            self.controls.SetAutoRepeatMode(match playback.repeat {
                RepeatMode::One => MediaPlaybackAutoRepeatMode::Track,
                RepeatMode::All => MediaPlaybackAutoRepeatMode::List,
                _ => MediaPlaybackAutoRepeatMode::None,
            })?;
            self.controls
                .SetShuffleEnabled(playback.shuffle == ShuffleMode::On)?;
            self.modes = Some(modes);
        }
        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        self.controls
            .SetPlaybackRate(playback.speed.effective_rate)?;
        let end = timespan(playback.duration);
        timeline.SetStartTime(TimeSpan::default())?;
        timeline.SetMinSeekTime(TimeSpan::default())?;
        timeline.SetEndTime(end)?;
        timeline.SetMaxSeekTime(end)?;
        timeline.SetPosition(timespan(playback.at(Instant::now()).min(playback.duration)))?;
        self.controls.UpdateTimelineProperties(&timeline)?;
        if !self.enabled {
            self.controls.SetIsEnabled(true)?;
            self.enabled = true;
        }
        Ok(())
    }
}

fn timespan(seconds: f64) -> TimeSpan {
    TimeSpan {
        Duration: if seconds.is_finite() {
            (seconds.max(0.) * 10_000_000.) as i64
        } else {
            0
        },
    }
}

fn thumbnail(bytes: &[u8]) -> Result<RandomAccessStreamReference> {
    // SAFETY: SHCreateMemStream copies the borrowed bytes; COM retains the
    // stream behind the reference after these local wrappers are dropped.
    let stream =
        unsafe { SHCreateMemStream(Some(bytes)) }.context("Cannot create media artwork stream")?;
    let stream: IRandomAccessStream =
        unsafe { CreateRandomAccessStreamOverStream(&stream, BSOS_DEFAULT)? };
    Ok(RandomAccessStreamReference::CreateFromStream(&stream)?)
}

impl Drop for Smtc {
    fn drop(&mut self) {
        let removers = [
            SystemMediaTransportControls::RemoveButtonPressed,
            SystemMediaTransportControls::RemovePlaybackPositionChangeRequested,
            SystemMediaTransportControls::RemoveShuffleEnabledChangeRequested,
            SystemMediaTransportControls::RemoveAutoRepeatModeChangeRequested,
        ];
        for (token, remove) in self.tokens.iter_mut().zip(removers) {
            if let Some(token) = token.take() {
                let _ = remove(&self.controls, token);
            }
        }
        let _ = self.controls.SetIsEnabled(false);
        // GetForWindow can keep the HWND's COM session alive after this owner.
        // Clear its retained artwork stream as well as our Rust-side metadata.
        if let Ok(updater) = self.controls.DisplayUpdater() {
            let _ = updater.ClearAll();
            let _ = updater.Update();
        }
    }
}

#[cfg(test)]
mod tests;
