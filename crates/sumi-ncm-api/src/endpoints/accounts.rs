use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn login_qr_key(&self) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            &NcmQuery::new(),
            "/api/login/qrcode/unikey",
            json!({ "type": 3 }),
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn login_qr_check(&self, key: &str) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            &NcmQuery::new(),
            "/api/login/qrcode/client/login",
            json!({ "type": 3, "key": key }),
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn daily_signin(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "type": query.get_or("type", "0").parse::<i64>().unwrap_or(0)
        });
        send(self, query, "/api/point/dailyTask", data, NcmCrypto::Eapi).await
    }

    pub async fn login_status(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/w/nuser/account/get",
            json!({}),
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn user_level(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(self, query, "/api/user/level", json!({}), NcmCrypto::Weapi).await
    }

    pub async fn logout(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(self, query, "/api/logout", json!({}), NcmCrypto::Eapi).await
    }

    pub async fn login_refresh(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/login/token/refresh",
            json!({}),
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn user_account(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/nuser/account/get",
            json!({}),
            NcmCrypto::Weapi,
        )
        .await
    }
}
