use super::*;

#[test]
fn queued_callbacks_do_not_survive_disable_and_reenable() {
    let (sender, receiver) = async_channel::bounded(2);
    send(&sender, 0, MediaAction::Seek(420_000_000));
    let super::super::Message::Native(Event::Media(old)) = receiver.try_recv().unwrap() else {
        panic!("media event expected");
    };
    assert!(old.action(1, false).is_none());
    assert!(old.action(2, true).is_none());
    // A late callback from the removed handler is rejected too.
    send(&sender, 0, MediaAction::Next);
    send(&sender, 2, MediaAction::Pause);
    let super::super::Message::Native(Event::Media(late)) = receiver.try_recv().unwrap() else {
        panic!("media event expected");
    };
    let super::super::Message::Native(Event::Media(current)) = receiver.try_recv().unwrap() else {
        panic!("media event expected");
    };
    assert!(late.action(2, true).is_none());
    assert!(matches!(
        current.action(2, true),
        Some(crate::actions::Action::Pause)
    ));
}

#[test]
fn clock_ticks_are_coalesced_but_transport_and_artwork_are_immediate() {
    let now = Instant::now();
    let mut playback = Playback::default();
    let mut gate = RefreshGate::default();
    assert!(gate.due(&playback, 0, now));
    gate.sent(&playback, 0, now);
    assert!(!gate.due(&playback, 0, now + Duration::from_secs(60)));
    playback.playing = true;
    playback.transport_revision += 1;
    assert!(gate.due(&playback, 0, now));
    gate.sent(&playback, 0, now);
    assert!(!gate.due(&playback, 0, now + Duration::from_secs(4)));
    assert!(gate.due(&playback, 0, now + Duration::from_secs(5)));
    assert!(gate.due(&playback, 1, now));
    playback.transport_revision += 1;
    assert!(gate.due(&playback, 0, now));
}

#[test]
fn media_requests_use_shared_absolute_controls() {
    assert_eq!(
        button(SystemMediaTransportControlsButton::Stop),
        Some(MediaAction::Pause)
    );
    assert_eq!(
        button(SystemMediaTransportControlsButton::FastForward),
        None
    );
    assert_eq!(repeat(MediaPlaybackAutoRepeatMode::Track), RepeatMode::One);
    assert_eq!(repeat(MediaPlaybackAutoRepeatMode::List), RepeatMode::All);
    assert!(matches!(
        MediaAction::Seek(125_000_000).action(),
        crate::actions::Action::SeekTo(12.5)
    ));
    assert_eq!(timespan(f64::NAN).Duration, 0);
    assert_eq!(timespan(-1.).Duration, 0);
}

#[test]
fn only_current_media_artwork_can_be_published() {
    let mut playback = Playback {
        media_id: Some("new".into()),
        ..Default::default()
    };
    let art = Artwork {
        media_id: Some("old".into()),
        bytes: std::sync::Arc::from([1]),
        ..Default::default()
    };
    assert!(!current_artwork(&playback, &art));
    playback.media_id = art.media_id.clone();
    assert!(current_artwork(&playback, &art));
    playback.transport_revision += 1;
    assert!(current_artwork(&playback, &art));
}

#[test]
#[ignore = "requires a Windows media session; creates one hidden owned HWND"]
fn windows_session_clears_metadata_on_drop_and_republishes_when_recreated() {
    use windows::{
        Win32::{
            System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
            UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW},
        },
        core::w,
    };
    struct Window(HWND);
    impl Drop for Window {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0).unwrap() };
        }
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED).unwrap() };
    let _apartment = Apartment;
    let window = Window(unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("Sumi SMTC contract"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            320,
            200,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    });
    let (sender, _receiver) = async_channel::bounded(4);
    let mut session = Smtc::new(window.0, sender.clone(), 1).unwrap();
    let controls = session.controls.clone();
    let playback = Playback {
        file_path: Some("local-fixture.wav".into()),
        media_id: Some("fixture".into()),
        title: "First title".into(),
        artist: "Local artist".into(),
        album: "Local album".into(),
        paused: true,
        duration: 180.,
        position: 42.,
        ..Default::default()
    };
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(1, 1, image::Rgba([190, 48, 48, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let art = Artwork {
        media_id: playback.media_id.clone(),
        bytes: std::sync::Arc::from(png.into_inner()),
        ..Default::default()
    };
    session.sync(&playback, &art).unwrap();
    assert!(controls.IsEnabled().unwrap());
    assert_eq!(
        controls.PlaybackStatus().unwrap(),
        MediaPlaybackStatus::Paused
    );
    assert!(controls.DisplayUpdater().unwrap().Thumbnail().is_ok());
    drop(session);
    assert!(!controls.IsEnabled().unwrap());
    let updater = controls.DisplayUpdater().unwrap();
    assert_eq!(updater.Type().unwrap(), MediaPlaybackType::Unknown);
    assert!(updater.MusicProperties().is_err());
    assert!(updater.Thumbnail().is_err());

    let mut session = Smtc::new(window.0, sender, 3).unwrap();
    session.sync(&playback, &art).unwrap();
    assert!(controls.IsEnabled().unwrap());
    assert_eq!(
        updater.MusicProperties().unwrap().Title().unwrap(),
        "First title"
    );
    assert!(updater.Thumbnail().is_ok());
    // Loading an uncovered track must clear both text and previous artwork.
    let next = Playback {
        file_path: Some("uncovered.wav".into()),
        media_id: Some("next".into()),
        title: "Second title".into(),
        ..Default::default()
    };
    session.sync(&next, &art).unwrap();
    let music = updater.MusicProperties().unwrap();
    assert_eq!(music.Title().unwrap(), "Second title");
    assert!(music.Artist().unwrap().is_empty());
    assert!(music.AlbumTitle().unwrap().is_empty());
    assert!(updater.Thumbnail().is_err());
    drop(session);
    assert!(!controls.IsEnabled().unwrap());
}
