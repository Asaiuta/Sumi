//! Lifetime and credential boundary for the optional raw HTTP proxy only.
//! Desktop consumers use the named typed NcmService operations. Route dispatch
//! and HTTP envelopes remain in the adapter; this owns admission and cancellation.
use super::*;
use ncm_api_rs::ApiResponse;

impl NcmService {
    pub fn forward_raw<E, F, Fut>(
        &self,
        mut query: Query,
        request: F,
    ) -> Result<Ticket<Result<ApiResponse, E>>, AppError>
    where
        E: Send + 'static,
        F: FnOnce(Arc<ApiClient>, Query) -> Fut + Send + 'static,
        Fut: Future<Output = Result<ApiResponse, E>> + Send + 'static,
    {
        self.perform(false, move |context| async move {
            bind_expected_account(&mut query, || {
                Ok(context.user_id.zip(context.cookie.clone()))
            })
            .map_err(AppError::Conflict)?;
            let suppress = query
                .params
                .remove("_ncm_no_active_cookie")
                .or_else(|| query.params.remove("no_active_cookie"))
                .or_else(|| query.params.remove("noCookie"))
                .is_some_and(|value| parse_bool(&value));
            if !suppress && query.cookie.is_none() {
                query.cookie = context.cookie.clone();
            }
            let result = request(context.client.clone(), query).await;
            // The raw registry includes mutations without a typed local projection.
            // A successful raw call invalidates provider views conservatively.
            if result
                .as_ref()
                .is_ok_and(|response| (200..300).contains(&response.status))
            {
                context
                    .commit(|state| {
                        state.changes.publish(&[Domain::Providers]);
                        Ok(())
                    })
                    .await?;
            }
            Ok(result)
        })
    }
}

fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Capture identity and credential in one database snapshot. An in-flight scoped
/// operation may finish for that account, but can never switch to a later login.
fn bind_expected_account(
    query: &mut Query,
    read: impl FnOnce() -> Result<Option<(i64, String)>, String>,
) -> Result<(), String> {
    let Some(expected) = query.params.remove("_ncm_user_id") else {
        return Ok(());
    };
    let expected = expected
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("Invalid expected NCM account")?;
    if query.cookie.is_some()
        || ["no_active_cookie", "_ncm_no_active_cookie", "noCookie"]
            .iter()
            .any(|key| {
                query
                    .params
                    .get(*key)
                    .is_some_and(|value| parse_bool(value))
            })
    {
        return Err("Account-scoped request cannot override credentials".into());
    }
    let (user, cookie) = read()?.ok_or("NCM account is no longer active")?;
    if user != expected || cookie.trim().is_empty() {
        return Err("NCM account changed; reload before retrying".into());
    }
    query.cookie = Some(cookie);
    Ok(())
}

#[cfg(test)]
mod account_scope_tests {
    use super::*;

    #[test]
    fn scoped_request_captures_one_credential_and_rejects_changed_accounts() {
        let mut query = Query::new().param("_ncm_user_id", "7").param("id", "[1,2]");
        bind_expected_account(&mut query, || Ok(Some((7, "MUSIC_U=fixture".into())))).unwrap();
        assert_eq!(query.cookie.as_deref(), Some("MUSIC_U=fixture"));
        assert!(!query.params.contains_key("_ncm_user_id"));
        assert_eq!(query.params["id"], "[1,2]");
        for account in [None, Some((8, "other".into())), Some((7, String::new()))] {
            let mut query = Query::new().param("_ncm_user_id", "7");
            assert!(bind_expected_account(&mut query, || Ok(account)).is_err());
            assert!(query.cookie.is_none());
        }
        let mut suppressed = Query::new()
            .param("_ncm_user_id", "7")
            .param("noCookie", "true");
        assert!(bind_expected_account(&mut suppressed, || panic!(
            "must reject before credential read"
        ))
        .is_err());
        let mut unscoped = Query::new();
        bind_expected_account(&mut unscoped, || {
            panic!("unscoped request keeps its existing path")
        })
        .unwrap();
    }
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn held_raw_proxy_reply_cannot_publish_after_account_change() {
        let dir = std::env::temp_dir().join(format!("sumi-raw-provider-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let pending = services
            .ncm()
            .forward_raw(Query::new(), move |_, query| async move {
                assert!(query.cookie.is_none());
                entered.send(()).unwrap();
                wait.await.unwrap();
                Ok::<_, ()>(ApiResponse {
                    status: 200,
                    body: serde_json::json!({"code":200}),
                    cookie: Vec::new(),
                })
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        services
            .accounts()
            .save(crate::app_database::NcmAccountUpsert {
                user_id: 1,
                cookie: "local-fixture".into(),
                nickname: None,
                avatar_url: None,
                vip_type: None,
                level: None,
                signin_at_ms: None,
            })
            .unwrap()
            .blocking_result()
            .unwrap();
        let revision = services.subscribe().unwrap().initial.providers;
        release.send(()).unwrap();
        assert!(matches!(
            pending.blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(services.subscribe().unwrap().initial.providers, revision);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
