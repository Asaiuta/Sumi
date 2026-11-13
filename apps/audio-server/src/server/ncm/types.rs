use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct NeteasePath {
    pub(super) tail: String,
}

#[derive(Deserialize)]
pub(super) struct UpsertNcmAccountRequest {
    pub(super) user_id: i64,
    pub(super) nickname: Option<String>,
    pub(super) avatar_url: Option<String>,
    pub(super) cookie: String,
    pub(super) vip_type: Option<i64>,
    pub(super) level: Option<i64>,
    pub(super) signin_at_ms: Option<i64>,
}

#[derive(Deserialize)]
pub(super) struct ActiveNcmAccountRequest {
    pub(super) user_id: i64,
}

#[derive(Deserialize)]
pub(super) struct NcmAccountPath {
    pub(super) user_id: i64,
}
