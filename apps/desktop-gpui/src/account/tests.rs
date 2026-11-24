use super::data::Accounts;
use sumi_app::application::accounts::{AccountSnapshot, AccountSummary};
#[test]
fn active_account_projection_requires_saved_credentials() {
    let accounts: Accounts = AccountSnapshot {
        revision: 1,
        active_user_id: Some(7),
        accounts: vec![AccountSummary {
            user_id: 7,
            nickname: Some("listener".into()),
            avatar_url: None,
            has_cookie: false,
            vip_type: None,
            level: None,
            signin_at_ms: None,
            added_at_ms: 0,
            refreshed_at_ms: 0,
        }],
    }
    .into();
    assert!(accounts.active().is_none());
    assert_eq!(accounts.accounts[0].user_id, 7);
}
