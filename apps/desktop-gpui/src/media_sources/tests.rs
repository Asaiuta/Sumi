use super::{Change, update};
use sumi_application::application::webdav::SaveSource;
use sumi_application::application::{AppOptions, AppRuntime};
#[test]
fn saved_source_projection_retains_identity_and_selected_default() {
    let root = std::env::temp_dir().join(format!("sumi-native-source-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&root)).unwrap();
    let sources = futures_lite::future::block_on(update(
        &app,
        Some(Change::Save(SaveSource {
            source_key: "one".into(),
            display_name: Some("NAS".into()),
            base_url: "http://127.0.0.1/dav".into(),
            username: Some("tester".into()),
            password: Some("fixture".into()),
            make_default: true,
        })),
    ))
    .unwrap();
    assert_eq!(sources.len(), 1);
    assert!(sources[0].is_default);
    assert_eq!(sources[0].display_name, "NAS");
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
