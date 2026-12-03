mod accounts;
mod catalog;
mod cloud;
mod comments;
mod discovery;
mod playlists;
mod radio;
mod search;
mod songs;

use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::Value;

pub(super) async fn send(
    client: &NcmApiClient,
    query: &NcmQuery,
    uri: &str,
    data: Value,
    crypto: NcmCrypto,
) -> Result<NcmApiResponse, NcmApiError> {
    client.request(uri, data, query.options(crypto)).await
}
