//! EQ control-plane to live callback coverage using the parent's silent fixture.
use sumi_app::{
    application::{AppServices, settings::PreviewPatch},
    audio_settings::AudioSettingsApplyState,
    config::EQ_BAND_KEYS,
    settings::PersistentSettingsUpdate,
};

pub(super) fn verify_live_equalizer(services: &AppServices) {
    let settings = services.settings();
    let updates = settings.subscribe().unwrap();
    let bands = EQ_BAND_KEYS
        .into_iter()
        .map(|key| (key.to_owned(), 0.))
        .collect();
    settings
        .commit(
            PersistentSettingsUpdate {
                eq_enabled: Some(true),
                eq_type: Some("FIR".into()),
                eq_preamp_db: Some(-6.),
                eq_bands: Some(bands),
                ..Default::default()
            },
            None,
            None,
        )
        .unwrap()
        .blocking_result()
        .unwrap()
        .unwrap();
    let applied = |mode: &str, enabled: bool, preamp: f64| {
        let state = updates.borrow();
        state.effective.eq_type == mode
            && state.effective.eq_enabled == enabled
            && state.effective.eq_preamp_db == preamp
            && state.apply_status.iter().all(|(field, status)| {
                !(field.starts_with("eq_") || *field == "fir_taps")
                    || status.state == AudioSettingsApplyState::Applied
            })
    };
    // Observe supervisor publication only. Polling SettingsService::snapshot
    // here would perform reconciliation itself and hide a broken supervisor.
    super::eventually(|| applied("FIR", true, -6.), "live FIR application receipt");
    let revision = updates.borrow().revision;
    let preview = settings
        .preview(
            "native-eq".into(),
            1,
            PreviewPatch::Equalizer {
                bands: [3.; 10],
                preamp_db: -3.,
            },
        )
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(preview.accepted);
    assert_eq!(preview.snapshot.revision, revision);
    assert_eq!(preview.snapshot.desired.eq_preamp_db, -6.);
    super::eventually(
        || applied("FIR", true, -3.),
        "coalesced FIR preview receipt",
    );
    assert_eq!(
        updates.borrow().effective.eq_bands.as_ref().unwrap()["31"],
        3.
    );
    settings
        .cancel_preview("native-eq".into())
        .unwrap()
        .blocking_result()
        .unwrap();
    super::eventually(|| applied("FIR", true, -6.), "FIR cancellation receipt");
    assert_eq!(updates.borrow().revision, revision);
    assert_eq!(
        updates.borrow().effective.eq_bands.as_ref().unwrap()["31"],
        0.
    );

    settings
        .commit(
            PersistentSettingsUpdate {
                eq_type: Some("IIR".into()),
                eq_preamp_db: Some(-9.),
                ..Default::default()
            },
            Some(revision),
            None,
        )
        .unwrap()
        .blocking_result()
        .unwrap()
        .unwrap();
    super::eventually(
        || applied("IIR", true, -9.),
        "live FIR drain to IIR receipt",
    );
    let revision = updates.borrow().revision;
    settings
        .commit(
            PersistentSettingsUpdate {
                eq_enabled: Some(false),
                eq_type: Some("FIR".into()),
                eq_preamp_db: Some(-2.),
                ..Default::default()
            },
            Some(revision),
            None,
        )
        .unwrap()
        .blocking_result()
        .unwrap()
        .unwrap();
    super::eventually(
        || applied("FIR", false, -2.),
        "disabled EQ preserves selection",
    );
}
