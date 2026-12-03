//! One serialized daily fetch, shared by the page and home hero.
use super::{
    browse,
    native_operations::{checked, require_user},
    *,
};
use crate::app_database::DailyArchiveError;
use crate::application::catalog::CatalogTrack;
use std::sync::atomic::AtomicU64;

impl From<DailyArchiveError> for AppError {
    fn from(error: DailyArchiveError) -> Self {
        match error {
            DailyArchiveError::HistoryNotFound { day } => Self::NotFound(format!(
                "The daily picks archive is missing or expired: {day}"
            )),
            DailyArchiveError::PayloadTooLarge => {
                Self::InvalidInput("Daily picks exceed the storage limit".into())
            }
            DailyArchiveError::Database(error) => Self::Database(error),
        }
    }
}

#[derive(Default)]
pub(crate) struct DailyRequests {
    lock: tokio::sync::Mutex<()>,
    completed: AtomicU64,
}

#[derive(Clone, Debug)]
pub struct DailyRequest {
    pub user_id: u64,
    pub account_revision: u64,
    pub day: Option<String>,
    pub refresh: bool,
}

#[derive(Clone, Debug)]
pub struct DailyRecommendations {
    pub today: String,
    pub day: String,
    pub days: Vec<String>,
    pub tracks: Vec<CatalogTrack>,
}

impl NcmService {
    pub fn daily_recommendations(
        &self,
        request: DailyRequest,
    ) -> Result<Ticket<DailyRecommendations>, AppError> {
        self.0.perform(false, move |context| async move {
            let client = context.client.clone();
            load(&context, request, |query| async move {
                client.recommend_songs(&query).await
            })
            .await
        })
    }
}

#[cfg(test)]
mod tests;

async fn load<F, Fut>(
    context: &RequestContext,
    request: DailyRequest,
    send: F,
) -> Result<DailyRecommendations, AppError>
where
    F: FnOnce(NcmQuery) -> Fut,
    Fut: Future<Output = Result<sumi_ncm_api::NcmApiResponse, NcmApiError>>,
{
    require_user(context, request.user_id)?;
    if request.account_revision != context.revision {
        return Err(AppError::Conflict(
            "The daily picks account has changed".into(),
        ));
    }
    let requests = &context.state.online.daily;
    let completed = requests.completed.load(Ordering::Acquire);
    let _guard = requests.lock.lock().await;
    context.commit(|_| Ok(())).await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| AppError::Failed(e.to_string()))?
        .as_secs() as i64;
    let mut archive = context
        .state
        .app_db
        .daily_archive(request.user_id, request.day.as_deref(), now)
        .map_err(AppError::from)?;
    let cached = archive.day != archive.today
        || !request.refresh
        || completed != requests.completed.load(Ordering::Acquire);
    let tracks = if let Some(saved) = archive.tracks.filter(|_| cached) {
        serde_json::from_str(&saved)
            .map_err(|e| AppError::Failed(format!("Could not read the daily picks archive:{e}")))?
    } else {
        let body = checked(
            send(NcmQuery::new().cookie(context.cookie.as_deref().unwrap_or_default())).await?,
        )?;
        let rows = body
            .pointer("/data/dailySongs")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                AppError::Upstream("The daily picks response has no track list".into())
            })?;
        let mut seen = std::collections::HashSet::new();
        let tracks: Vec<_> = rows
            .iter()
            .filter_map(browse::song)
            .filter(|entry| seen.insert(entry.id))
            .take(30)
            .collect();
        let saved = serde_json::to_string(&tracks).map_err(|e| AppError::Failed(e.to_string()))?;
        let user = request.user_id;
        let day = archive.day.clone();
        context
            .commit(move |state| {
                state
                    .app_db
                    .save_daily_archive(user, &day, &saved)
                    .map_err(AppError::from)
            })
            .await?;
        requests.completed.fetch_add(1, Ordering::AcqRel);
        if !archive.days.contains(&archive.day) {
            archive.days.insert(0, archive.day.clone());
        }
        tracks
    };
    Ok(DailyRecommendations {
        today: archive.today,
        day: archive.day,
        days: archive.days,
        tracks,
    })
}
