use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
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
