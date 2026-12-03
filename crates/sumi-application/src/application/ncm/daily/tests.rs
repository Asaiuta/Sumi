use super::*;
use crate::{
    app_database::NcmAccountUpsert,
    application::{AppOptions, AppRuntime},
};
use serde_json::json;

#[test]
fn daily_archive_is_reused_and_failure_does_not_replace_it() {
    let dir = std::env::temp_dir().join(format!("sumi-daily-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let account = app
        .accounts()
        .save(NcmAccountUpsert {
            user_id: 7,
            cookie: "fixture".into(),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    let request = DailyRequest {
        user_id: 7,
        account_revision: account.revision,
        day: None,
        refresh: false,
    };
    let first_request = request.clone();
    let first = app.ncm().0.perform(false, move |context| async move {
        load(&context, first_request, |query| async move {
            assert_eq!(query.cookie.as_deref(), Some("fixture"));
            Ok(sumi_ncm_api::NcmApiResponse { status: 200, cookie: vec![], body: json!({"code":200,"data":{"dailySongs":[{"id":10,"name":"One"},{"id":10,"name":"Duplicate"},{"id":11,"name":"Two","h":{"br":320000}}]}}) })
        }).await
    }).unwrap().blocking_result().unwrap();
    assert_eq!(first.tracks.len(), 2);
    assert_eq!(first.days, vec![first.today.clone()]);
    for refresh in [false, true, false] {
        let mut request = request.clone();
        request.refresh = refresh;
        let result = app
            .ncm()
            .0
            .perform(false, move |context| async move {
                load(&context, request, |_| async move {
                    assert!(refresh, "cached read dispatched upstream");
                    Err(NcmApiError::InvalidRequest("offline fixture".into()))
                })
                .await
            })
            .unwrap()
            .blocking_result();
        if refresh {
            assert!(result.is_err());
        } else {
            let result = result.unwrap();
            assert_eq!(result.tracks[1].quality_label.as_deref(), Some("HQ"));
            assert_eq!(result.tracks[0].id, crate::TrackId::Ncm(10));
        }
    }
    owner.shutdown().unwrap();
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let account = app
        .accounts()
        .snapshot()
        .unwrap()
        .blocking_result()
        .unwrap();
    let restored = app
        .ncm()
        .daily_recommendations(DailyRequest {
            account_revision: account.revision,
            ..request
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(restored.tracks.len(), 2);
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

fn account(user_id: i64) -> NcmAccountUpsert {
    NcmAccountUpsert {
        user_id,
        cookie: "fixture".into(),
        nickname: None,
        avatar_url: None,
        vip_type: None,
        level: None,
        signin_at_ms: None,
    }
}

#[test]
fn concurrent_refresh_is_coalesced_and_account_round_trip_cannot_write_archive() {
    let dir = std::env::temp_dir().join(format!("sumi-daily-held-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let identity = app
        .accounts()
        .save(account(7))
        .unwrap()
        .blocking_result()
        .unwrap();
    let request = DailyRequest {
        user_id: 7,
        account_revision: identity.revision,
        day: None,
        refresh: true,
    };
    let (entered, started) = std::sync::mpsc::channel();
    let (release, held) = tokio::sync::oneshot::channel();
    let first_request = request.clone();
    let first = app
        .ncm()
        .0
        .perform(false, move |context| async move {
            load(&context, first_request, move |_| async move {
                entered.send(()).unwrap();
                held.await.unwrap();
                Ok(sumi_ncm_api::NcmApiResponse {
                    status: 200,
                    cookie: vec![],
                    body: json!({"code":200,"data":{"dailySongs":[{"id":10,"name":"One"}]}}),
                })
            })
            .await
        })
        .unwrap();
    started
        .recv_timeout(std::time::Duration::from_secs(3))
        .unwrap();
    let (queued, waiting) = std::sync::mpsc::channel();
    let second_request = request.clone();
    let second = app
        .ncm()
        .0
        .perform(false, move |context| async move {
            let pending = load(&context, second_request, |_| async {
                panic!("refresh dispatched twice")
            });
            tokio::pin!(pending);
            std::future::poll_fn(|cx| {
                assert!(pending.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            queued.send(()).unwrap();
            pending.await
        })
        .unwrap();
    waiting
        .recv_timeout(std::time::Duration::from_secs(3))
        .unwrap();
    release.send(()).unwrap();
    assert_eq!(first.blocking_result().unwrap().tracks.len(), 1);
    assert_eq!(second.blocking_result().unwrap().tracks.len(), 1);

    let (entered, started) = std::sync::mpsc::channel();
    let (release, held) = tokio::sync::oneshot::channel();
    let stale = app
        .ncm()
        .0
        .perform(false, move |context| async move {
            load(&context, request, move |_| async move {
                entered.send(()).unwrap();
                held.await.unwrap();
                Ok(sumi_ncm_api::NcmApiResponse {
                    status: 200,
                    cookie: vec![],
                    body: json!({"code":200,"data":{"dailySongs":[{"id":99,"name":"Stale"}]}}),
                })
            })
            .await
        })
        .unwrap();
    started
        .recv_timeout(std::time::Duration::from_secs(3))
        .unwrap();
    app.accounts()
        .save(account(8))
        .unwrap()
        .blocking_result()
        .unwrap();
    let identity = app
        .accounts()
        .save(account(7))
        .unwrap()
        .blocking_result()
        .unwrap();
    release.send(()).unwrap();
    assert!(matches!(
        stale.blocking_result(),
        Err(AppError::Conflict(_))
    ));
    let saved = app
        .ncm()
        .daily_recommendations(DailyRequest {
            user_id: 7,
            account_revision: identity.revision,
            day: None,
            refresh: false,
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(saved.tracks[0].id, crate::TrackId::Ncm(10));
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
