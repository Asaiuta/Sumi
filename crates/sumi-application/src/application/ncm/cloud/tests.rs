use super::*;
use crate::{
    TrackId,
    app_database::NcmAccountUpsert,
    application::{AppOptions, AppRuntime, AppServices},
};
use serde_json::json;
use std::time::Duration;
use sumi_ncm_api::{NcmApiError, NcmApiResponse};

fn account(app: &AppServices, id: i64) -> u64 {
    app.accounts()
        .save(NcmAccountUpsert {
            user_id: id,
            cookie: format!("fixture-{id}"),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        })
        .unwrap()
        .blocking_result()
        .unwrap()
        .revision
}

fn request(revision: u64) -> CloudMatchRequest {
    CloudMatchRequest {
        account_revision: Some(revision),
        user_id: 7,
        song_id: TrackId::Ncm(11),
        adjust_song_id: TrackId::Ncm(22),
    }
}

fn response(body: serde_json::Value) -> NcmApiResponse {
    NcmApiResponse {
        status: 200,
        body,
        cookie: vec![],
    }
}

#[test]
fn match_checks_business_response_and_publishes_only_confirmed_success() {
    let dir = std::env::temp_dir().join(format!("sumi-cloud-match-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let revision = account(&app, 7);
    for (body, expected) in [
        (
            json!({"code":403,"message":"owned rejection"}),
            Err(AppError::Upstream("owned rejection".into())),
        ),
        (
            json!({"code":500,"msg":"owned failure"}),
            Err(AppError::Upstream("owned failure".into())),
        ),
        (
            json!({}),
            Err(AppError::OutcomeUnknown(
                "NCM cloud match response omitted its status code".into(),
            )),
        ),
        (json!({"code":200}), Ok(())),
    ] {
        let before = app.subscribe().unwrap().initial.providers;
        let result = app
            .ncm()
            .0
            .perform(true, move |context| async move {
                match_with(&context, request(revision), |query| async move {
                    assert_eq!(query.params["uid"], "7");
                    assert_eq!(query.params["sid"], "11");
                    assert_eq!(query.params["asid"], "22");
                    assert_eq!(query.cookie.as_deref(), Some("fixture-7"));
                    Ok(response(body))
                })
                .await
            })
            .unwrap()
            .blocking_result();
        match (result, &expected) {
            (Ok(()), Ok(())) => {}
            (Err(AppError::Upstream(actual)), Err(AppError::Upstream(expected)))
            | (Err(AppError::OutcomeUnknown(actual)), Err(AppError::OutcomeUnknown(expected))) => {
                assert_eq!(&actual, expected);
            }
            (actual, expected) => panic!("expected {expected:?}, got {actual:?}"),
        }
        assert_eq!(
            app.subscribe().unwrap().initial.providers > before,
            expected.is_ok()
        );
    }
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_or_replaced_account_never_dispatches_match() {
    let dir = std::env::temp_dir().join(format!("sumi-cloud-invalid-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let revision = account(&app, 7);
    for (user, source, target, rev) in [
        (0, TrackId::Ncm(11), TrackId::Ncm(22), revision),
        (8, TrackId::Ncm(11), TrackId::Ncm(22), revision),
        (7, TrackId::Ncm(0), TrackId::Ncm(22), revision),
        (7, TrackId::Ncm(11), TrackId::Ncm(11), revision),
        (7, TrackId::Ncm(11), TrackId::Ncm(u64::MAX), revision),
        (7, TrackId::Ncm(11), TrackId::Ncm(22), revision + 1),
        (
            7,
            TrackId::Qq(*b"001qvvgF38HVc4"),
            TrackId::Ncm(22),
            revision,
        ),
        (7, TrackId::Ncm(11), TrackId::Kugou([1; 16]), revision),
    ] {
        let result = app
            .ncm()
            .0
            .perform(true, move |context| async move {
                match_with(
                    &context,
                    CloudMatchRequest {
                        user_id: user,
                        song_id: source,
                        adjust_song_id: target,
                        account_revision: Some(rev),
                    },
                    |_| async { panic!("invalid match reached provider") },
                )
                .await
            })
            .unwrap()
            .blocking_result();
        assert!(matches!(
            result,
            Err(AppError::InvalidInput(_) | AppError::Conflict(_))
        ));
    }
    account(&app, 8);
    account(&app, 7);
    let result = app
        .ncm()
        .0
        .perform(true, move |context| async move {
            match_with(&context, request(revision), |_| async {
                panic!("old dialog reached provider")
            })
            .await
        })
        .unwrap()
        .blocking_result();
    assert!(matches!(result, Err(AppError::Conflict(_))));
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn held_match_success_and_failure_cannot_publish_after_account_round_trip() {
    let dir = std::env::temp_dir().join(format!("sumi-cloud-race-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    for success in [true, false] {
        let revision = account(&app, 7);
        let (entered, observed) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let before = app.subscribe().unwrap().initial.providers;
        let pending = app
            .ncm()
            .0
            .perform(true, move |context| async move {
                match_with(&context, request(revision), |_| async move {
                    entered.send(()).unwrap();
                    wait.await.unwrap();
                    if success {
                        Ok(response(json!({"code":200})))
                    } else {
                        Err(NcmApiError::Api {
                            http_status: 200,
                            api_code: Some(403),
                            message: "held rejection".into(),
                        })
                    }
                })
                .await
            })
            .unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        account(&app, 8);
        account(&app, 7);
        release.send(()).unwrap();
        assert!(matches!(
            pending.blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(app.subscribe().unwrap().initial.providers, before);
    }
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn account_change_after_capture_rejects_before_dispatch() {
    let dir = std::env::temp_dir().join(format!("sumi-cloud-admission-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let revision = account(&app, 7);
    let (entered, observed) = std::sync::mpsc::channel();
    let (release, wait) = tokio::sync::oneshot::channel();
    let pending = app
        .ncm()
        .0
        .perform(true, move |context| async move {
            entered.send(()).unwrap();
            wait.await.unwrap();
            match_with(&context, request(revision), |_| async {
                panic!("obsolete account reached provider")
            })
            .await
        })
        .unwrap();
    observed.recv_timeout(Duration::from_secs(2)).unwrap();
    account(&app, 8);
    release.send(()).unwrap();
    assert!(matches!(
        pending.blocking_result(),
        Err(AppError::Conflict(_))
    ));
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
