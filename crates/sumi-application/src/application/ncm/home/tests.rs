use super::*;
use crate::{
    app_database::NcmAccountUpsert,
    application::{AppOptions, AppRuntime, AppServices},
};
use serde_json::json;
use std::sync::{Arc, Mutex};

fn save(app: &AppServices, user: i64) -> u64 {
    app.accounts()
        .save(NcmAccountUpsert {
            user_id: user,
            cookie: format!("fixture-{user}"),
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

fn response(body: serde_json::Value) -> NcmApiResponse {
    NcmApiResponse {
        status: 200,
        body,
        cookie: vec![],
    }
}

#[test]
fn home_fetches_only_visible_sections_and_preserves_partial_failure() {
    let dir = std::env::temp_dir().join(format!("sumi-home-feed-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    for user in [None, Some(7)] {
        let revision = user.map_or(0, |user| save(&app, user));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let observed = calls.clone();
        let feed = app
            .ncm()
            .0
            .perform(false, move |context| async move {
                feed_with(
                    &context,
                    HomeFeedRequest {
                        user_id: user,
                        account_revision: revision,
                    },
                    |section, query| {
                        observed.lock().unwrap().push(section);
                        assert_eq!(query.cookie, user.map(|id| format!("fixture-{id}")));
                        async move {
                            Ok(response(match section {
                                Section::Recommended(true) => {
                                    json!({"code":200,"recommend":[{"id":7,"name":"Personal"}]})
                                }
                                Section::Recommended(false) => {
                                    json!({"code":200,"result":[{"id":8,"name":"Public"}]})
                                }
                                Section::Radar(id) if id == RADAR_IDS[0] => {
                                    json!({"code":403,"message":"radar denied"})
                                }
                                Section::Radar(id) => {
                                    json!({"code":200,"playlist":{"id":id,"name":"Radar"}})
                                }
                                Section::Albums => json!({"code":200,"albums":[]}),
                                Section::Artists => json!({"code":200,"artists":[]}),
                            }))
                        }
                    },
                )
                .await
            })
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().len(),
            if user.is_some() { 10 } else { 3 }
        );
        assert_eq!(
            feed.recommended_playlists[0].title,
            if user.is_some() { "Personal" } else { "Public" }
        );
        assert_eq!(
            feed.radar_playlists.len(),
            if user.is_some() { 6 } else { 0 }
        );
        assert_eq!(feed.errors.len(), usize::from(user.is_some()));
        if user.is_some() {
            assert!(feed.errors[0].message.contains("radar denied"));
        }
    }
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn home_rejects_stale_identity_revision_and_held_reply() {
    let dir = std::env::temp_dir().join(format!("sumi-home-account-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let old = save(&app, 7);
    save(&app, 8);
    let revision = save(&app, 7);
    for request in [
        HomeFeedRequest {
            user_id: None,
            account_revision: revision,
        },
        HomeFeedRequest {
            user_id: Some(8),
            account_revision: revision,
        },
        HomeFeedRequest {
            user_id: Some(7),
            account_revision: old,
        },
    ] {
        let result = app
            .ncm()
            .0
            .perform(false, move |context| async move {
                feed_with(&context, request, |_, _| async {
                    panic!("stale feed reached SDK")
                })
                .await
            })
            .unwrap()
            .blocking_result();
        assert!(matches!(result, Err(AppError::Conflict(_))));
    }
    let (started, entered) = std::sync::mpsc::channel();
    let (release, held) = tokio::sync::watch::channel(false);
    let ticket = app
        .ncm()
        .0
        .perform(false, move |context| async move {
            feed_with(
                &context,
                HomeFeedRequest {
                    user_id: Some(7),
                    account_revision: revision,
                },
                |_, _| {
                    let mut held = held.clone();
                    started.send(()).unwrap();
                    async move {
                        held.wait_for(|released| *released).await.unwrap();
                        Ok(response(json!({"code":200})))
                    }
                },
            )
            .await
        })
        .unwrap();
    entered
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    save(&app, 8);
    save(&app, 7);
    release.send(true).unwrap();
    assert!(matches!(
        ticket.blocking_result(),
        Err(AppError::Conflict(_))
    ));
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn home_missing_business_code_is_failure_and_card_count_is_bounded() {
    let dir = std::env::temp_dir().join(format!("sumi-home-errors-{}", rand::random::<u64>()));
    let (owner, app) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let feed = app.ncm().0.perform(false, |context| async move {
        feed_with(&context, HomeFeedRequest { user_id: None, account_revision: 0 }, |section, _| async move {
            Ok(response(if section == Section::Recommended(false) {
                json!({"code":200,"result":(1..=50).map(|id|json!({"id":id,"name":"Public"})).collect::<Vec<_>>()})
            } else { json!({}) }))
        }).await
    }).unwrap().blocking_result().unwrap();
    assert_eq!(feed.errors.len(), 2);
    assert_eq!(feed.recommended_playlists.len(), CARD_LIMIT);
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
