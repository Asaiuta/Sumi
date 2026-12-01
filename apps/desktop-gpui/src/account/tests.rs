use super::data::{Accounts, active, active_user_id};
use sumi_application::application::accounts::{AccountSnapshot, AccountSummary};
#[test]
fn active_account_requires_saved_credentials_and_converts_service_identity() {
    let mut accounts: Accounts = AccountSnapshot {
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
    };
    assert!(active(&accounts).is_none());
    assert_eq!(active_user_id(&accounts), None);
    assert_eq!(accounts.accounts[0].user_id, 7);

    accounts.accounts[0].has_cookie = true;
    assert_eq!(active(&accounts).map(|account| account.user_id), Some(7));
    assert_eq!(active_user_id(&accounts), Some(7));
}
