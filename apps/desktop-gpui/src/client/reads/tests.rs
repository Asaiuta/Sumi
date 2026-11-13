use super::*;
use lyne_app::application::{AppOptions, AppRuntime};

#[test]
fn metadata_request_replacement_cancels_only_the_obsolete_generation() {
    let mut request = MetadataRequest::default();
    let previous = request.cancel.clone();
    request.replace(TrackIdentity {
        path: Some("first.flac".into()),
        ..Default::default()
    });
    assert!(previous.is_cancelled());
    assert!(!request.cancel.is_cancelled());
    assert_eq!(request.generation, 1);
    let current = request.cancel.clone();
    request.replace(TrackIdentity {
        path: Some("second.flac".into()),
        ..Default::default()
    });
    assert!(current.is_cancelled());
    assert!(!request.cancel.is_cancelled());
    assert_eq!(request.generation, 2);
}

#[test]
fn account_change_invalidates_same_track_and_shutdown_prevents_new_metadata_work() {
    let directory =
        std::env::temp_dir().join(format!("lyne-lyric-projection-{}", rand::random::<u64>()));
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
    let client = Client::connect(services).unwrap();
    let reads = &client.reads;
    let request = reads.0.track.lock().unwrap().clone();
    reads.account_changed();
    assert!(request.cancel.is_cancelled());
    let replaced = reads.0.track.lock().unwrap().clone();
    assert_eq!(replaced.identity, request.identity);
    assert_eq!(replaced.generation, request.generation + 1);
    assert!(
        !reads.publish_current(&request.identity, request.generation, || panic!(
            "stale publication"
        ))
    );
    assert!(reads.publish_current(&replaced.identity, replaced.generation, || {}));
    reads.shutdown();
    assert!(replaced.cancel.is_cancelled());
    reads.account_changed();
    reads.playback_changed();
    let closed = reads.0.track.lock().unwrap().clone();
    assert_eq!(closed.generation, replaced.generation);
    assert!(closed.cancel.is_cancelled());
    assert!(
        !reads.publish_current(&closed.identity, closed.generation, || panic!(
            "publication after shutdown"
        ))
    );
    client.shutdown().unwrap();
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}
