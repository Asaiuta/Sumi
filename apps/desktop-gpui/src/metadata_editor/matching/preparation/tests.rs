use super::*;
use sumi_application::{
    TrackId,
    application::catalog::{CatalogTrack, CollectionReference},
};
#[test]
fn candidate_assets_are_atomic_and_reject_late_cancel_or_account_change() {
    use super::{Candidate, prepare_with};
    use futures_lite::future::block_on;
    use sumi_application::application::ncm::types::ResolvedNcmTrackLyrics;
    use sumi_application::application::{AppOptions, AppRuntime, jobs::Cancellation};
    let directory =
        std::env::temp_dir().join(format!("sumi-tag-assets-{:016x}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let mut track = CatalogTrack::unresolved(TrackId::Ncm(1));
    track.title = "Matched title".into();
    track.artists = vec![CollectionReference {
        id: None,
        name: "Matched artist".into(),
    }];
    track.album = Some(CollectionReference {
        id: None,
        name: "Matched album".into(),
    });
    let candidate = Candidate::from_track(track).unwrap();
    let revision = app
        .accounts()
        .snapshot()
        .unwrap()
        .blocking_result()
        .unwrap()
        .revision;
    let assets = || ResolvedNcmTrackLyrics {
        song_id: TrackId::Ncm(1),
        lyrics: vec![],
        source_format: None,
        instrumental: false,
    };
    let patch = block_on(prepare_with(
        &app,
        candidate.clone(),
        revision,
        Cancellation::default(),
        |_, _| async { Ok((assets(), None)) },
    ))
    .unwrap();
    assert_eq!(
        patch.fields[Field::Title.index()].as_deref(),
        Some("Matched title")
    );
    assert_eq!(
        patch.fields[Field::Artist.index()].as_deref(),
        Some("Matched artist")
    );
    assert_eq!(
        patch.fields[Field::Album.index()].as_deref(),
        Some("Matched album")
    );
    assert!(patch.fields[3..].iter().all(Option::is_none));
    assert!(matches!(patch.cover, super::CoverChange::Keep));
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let bytes = png.into_inner();
    let with_assets = block_on(prepare_with(
        &app,
        candidate.clone(),
        revision,
        Cancellation::default(),
        |_, _| async {
            let mut lyrics = assets();
            lyrics.lyrics = sumi_application::application::lyrics::read_lyric_lines_from_payload(
                &serde_json::json!({"lrc":{"lyric":"[00:01.23]Test line"}}),
            )
            .map_err(anyhow::Error::msg)?;
            Ok((lyrics, Some(bytes.clone())))
        },
    ))
    .unwrap();
    assert_eq!(
        with_assets.fields[Field::Lyrics.index()].as_deref(),
        Some("[00:01.23]Test line\n")
    );
    assert!(matches!(with_assets.cover, super::CoverChange::Replace(ref b) if b.as_ref() == bytes));
    let error = block_on(prepare_with(
        &app,
        candidate.clone(),
        revision,
        Cancellation::default(),
        |_, _| async { anyhow::bail!("cover transport failed") },
    ))
    .err()
    .unwrap();
    assert!(error.to_string().contains("cover transport"));
    let invalid = block_on(prepare_with(
        &app,
        candidate.clone(),
        revision,
        Cancellation::default(),
        |_, _| async { Ok((assets(), Some(vec![1, 2, 3]))) },
    ));
    assert!(invalid.is_err());
    let cancel = Cancellation::default();
    let late = cancel.clone();
    assert!(
        block_on(prepare_with(
            &app,
            candidate.clone(),
            revision,
            cancel,
            |_, _| async {
                late.cancel();
                Ok((assets(), None))
            }
        ))
        .is_err()
    );
    let changed = block_on(prepare_with(
        &app,
        candidate,
        revision,
        Cancellation::default(),
        |_, _| async {
            app.accounts().clear()?.result().await?;
            Ok((assets(), None))
        },
    ));
    assert!(changed.err().unwrap().to_string().contains("账号已切换"));
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn stale_account_and_cancelled_candidate_stop_before_provider_io() {
    use super::{Candidate, prepare};
    use sumi_application::application::{AppOptions, AppRuntime, jobs::Cancellation};
    let directory =
        std::env::temp_dir().join(format!("sumi-tag-match-{:016x}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let candidate = Candidate::from_track(CatalogTrack::unresolved(TrackId::Ncm(1))).unwrap();
    let stale = futures_lite::future::block_on(prepare(
        &app,
        candidate.clone(),
        u64::MAX,
        Cancellation::default(),
    ));
    assert!(stale.err().unwrap().to_string().contains("账号已切换"));
    let cancel = Cancellation::default();
    cancel.cancel();
    let result = futures_lite::future::block_on(prepare(&app, candidate, 0, cancel));
    assert!(result.is_err());
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}
