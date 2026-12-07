use super::*;
use crate::{
    TrackId,
    app_database::NcmAccountUpsert,
    application::{AppOptions, AppRuntime},
};
use serde_json::json;

#[test]
fn personalized_operations_reject_wrong_accounts_before_sdk_dispatch() {
    let dir = std::env::temp_dir().join(format!("sumi-personal-tracks-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let ncm = app.ncm();
    assert!(matches!(
        ncm.daily_tracks(7).unwrap().blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(matches!(
        ncm.personal_fm(7).unwrap().blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(matches!(
        ncm.heartbeat(HeartbeatTracksRequest {
            user_id: 7,
            song_id: TrackId::Ncm(1),
            playlist_id: 2,
            start_song_id: None,
            count: None,
        })
        .unwrap()
        .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(matches!(
        ncm.trash_personal_fm(PersonalFmTrashRequest {
            played_secs: None,
            user_id: 7,
            song_id: TrackId::Ncm(1),
        })
        .unwrap()
        .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    assert!(matches!(
        ncm.dislike_daily_song(DailySongDislikeRequest {
            user_id: 7,
            song_id: TrackId::Ncm(1),
        })
        .unwrap()
        .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn personalized_business_failures_never_publish_mutation_success() {
    let dir =
        std::env::temp_dir().join(format!("sumi-personal-response-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    app.accounts()
        .save(NcmAccountUpsert {
            user_id: 7,
            cookie: "fixture-7".into(),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    for body in [
        json!({"code":403,"msg":"rejected"}),
        json!({}),
        json!({"code":200,"data":[]}),
    ] {
        let success = body["code"] == 200;
        let before = app.subscribe().unwrap().initial.providers;
        let result = app
            .ncm()
            .0
            .perform(true, move |context| async move {
                account_response(&context, 7, NcmQuery::new(), |query| async move {
                    assert_eq!(query.cookie.as_deref(), Some("fixture-7"));
                    Ok(sumi_ncm_api::NcmApiResponse {
                        status: 200,
                        body,
                        cookie: vec![],
                    })
                })
                .await
            })
            .unwrap()
            .blocking_result();
        assert_eq!(result.is_ok(), success);
        assert_eq!(app.subscribe().unwrap().initial.providers > before, success);
    }
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
