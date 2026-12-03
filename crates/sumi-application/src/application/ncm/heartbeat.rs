//! NetEase heartbeat recommendation fetch; queue application belongs to QueueService.
use super::{browse, native_operations::checked, AppError, NcmQuery, RequestContext};
use crate::{application::catalog::CatalogTrack, TrackId};

pub(in crate::application) async fn fetch(
    context: &RequestContext,
    user: u64,
    seed: Option<TrackId>,
) -> Result<Vec<CatalogTrack>, AppError> {
    let query = NcmQuery::new().cookie(context.cookie.as_deref().unwrap_or_default());
    let lists = checked(
        context
            .client
            .user_playlist(
                &query
                    .clone()
                    .param("uid", &user.to_string())
                    .param("limit", "1"),
            )
            .await?,
    )?;
    let playlist = lists["playlist"]
        .as_array()
        .and_then(|rows| rows.first())
        .and_then(|row| row["id"].as_u64())
        .filter(|id| *id > 0)
        .ok_or_else(|| AppError::NotFound("No seed track is available for Heart Mode".into()))?;
    let seed = match seed {
        Some(seed) => seed,
        None => {
            let likes = checked(
                context
                    .client
                    .likelist(&query.clone().param("uid", &user.to_string()))
                    .await?,
            )?;
            let ids = likes["ids"]
                .as_array()
                .ok_or_else(|| AppError::Upstream("A liked track has no identifier".into()))?;
            use rand::seq::IteratorRandom;
            let id = ids
                .iter()
                .filter_map(serde_json::Value::as_u64)
                .filter(|id| *id > 0)
                .choose(&mut rand::thread_rng())
                .ok_or_else(|| {
                    AppError::NotFound("No seed track is available for Heart Mode".into())
                })?;
            crate::TrackId::Ncm(id)
        }
    };
    let body = checked(
        context
            .client
            .playmode_intelligence_list(
                &query
                    .param("id", &seed.local().to_string())
                    .param("sid", &seed.local().to_string())
                    .param("pid", &playlist.to_string())
                    .param("count", "1"),
            )
            .await?,
    )?;
    let rows = body["data"]
        .as_array()
        .ok_or_else(|| AppError::Upstream("The Heart Mode response has no track list".into()))?;
    let mut seen = std::collections::HashSet::new();
    let tracks = rows
        .iter()
        .filter_map(|row| browse::song(&row["songInfo"]))
        .filter(|track| seen.insert(track.id))
        .take(500)
        .collect::<Vec<_>>();
    Ok(tracks)
}
