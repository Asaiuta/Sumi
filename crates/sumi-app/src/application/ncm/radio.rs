//! A bounded FM pool outside the persistent queue. Refill has no transport intent.
use super::{
    browse::{self, Entry, Kind},
    native_operations::{checked, require_user},
    *,
};
use crate::application::{playback::queue_state, queue::QueueStart, state::AppState};
use parking_lot::Mutex;
use std::collections::VecDeque;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FmMode {
    #[default]
    Default,
    Familiar,
    Explore,
    SceneRcmd,
}

impl FmMode {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Default => "DEFAULT",
            Self::Familiar => "FAMILIAR",
            Self::Explore => "EXPLORE",
            Self::SceneRcmd => "SCENE_RCMD",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FmOptions {
    pub mode: FmMode,
    pub submode: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneCategory {
    Activities,
    Mood,
    Genres,
}

pub const SCENES: &[(SceneCategory, &[(&str, &str)])] = &[
    (
        SceneCategory::Activities,
        &[
            ("EXERCISE", "运动"),
            ("FOCUS", "专注"),
            ("SLEEP_HELP", "助眠"),
            ("COMMUTE", "出行"),
            ("COFFEE_SHOP", "咖啡馆"),
            ("TAKE_SHOWER", "洗澡"),
            ("GAMES", "游戏"),
        ],
    ),
    (
        SceneCategory::Mood,
        &[
            ("RELAX", "放松"),
            ("CHEERFUL", "欢快"),
            ("NIGHT_EMO", "伤感"),
            ("CURE", "治愈"),
            ("LYRICAL", "抒情"),
            ("SWEET", "情歌"),
            ("INSPIRATIONAL", "励志"),
            ("RAINY", "雨天"),
        ],
    ),
    (
        SceneCategory::Genres,
        &[
            ("GUOFENG", "国风"),
            ("CHINESE", "华语"),
            ("ENGLISH", "欧美"),
            ("YUEYU", "粤语"),
            ("JAPANESE", "日语"),
            ("K_POP", "K-Pop"),
            ("FRANCH", "法语"),
            ("GLOBAL", "全球"),
            ("ELECTRONIC", "电音"),
            ("RAP", "说唱"),
            ("ROCK", "摇滚"),
            ("FOLK", "民谣"),
            ("ACG", "二次元"),
            ("LIGHT", "轻音乐"),
            ("JAZZ", "爵士"),
            ("GUDIAN", "古典"),
            ("RHYTHM_BLUES", "R&B"),
            ("BLUE", "蓝调"),
            ("PUNK", "放克"),
            ("DANCE", "舞蹈"),
            ("LATIN", "拉丁"),
            ("COUNTRY", "乡村乐"),
            ("MANYAO", "慢摇DJ"),
            ("JINGDIAN", "经典"),
            ("ORIGINAL_MUSICIAL", "宝藏原创"),
            ("MUSICAL", "音乐剧"),
            ("YINGSHI", "影视"),
        ],
    ),
];

impl FmOptions {
    fn validate(&self) -> Result<(), AppError> {
        let valid = match self.mode {
            FmMode::SceneRcmd => self.submode.as_deref().is_some_and(|key| {
                SCENES
                    .iter()
                    .flat_map(|(_, items)| *items)
                    .any(|(id, _)| *id == key)
            }),
            _ => self.submode.is_none(),
        };
        if valid {
            Ok(())
        } else {
            Err(AppError::InvalidInput("请选择有效的 FM 模式或场景".into()))
        }
    }
}

#[derive(Default)]
pub(crate) struct Radio {
    state: Mutex<Pool>,
    fetch: tokio::sync::Mutex<()>,
    prefetch: Mutex<Option<u64>>,
}

#[derive(Default)]
struct Pool {
    user: Option<u64>,
    generation: u64,
    options: FmOptions,
    tracks: VecDeque<Entry>,
}

impl Radio {
    pub(crate) fn options(&self) -> Option<FmOptions> {
        let pool = self.state.lock();
        pool.user.map(|_| pool.options.clone())
    }
    pub(crate) fn active(&self) -> bool {
        self.state.lock().user.is_some()
    }
    pub(crate) fn exit(&self) -> bool {
        let mut pool = self.state.lock();
        let active = pool.user.take().is_some();
        pool.generation = pool.generation.wrapping_add(1);
        pool.tracks.clear();
        *self.prefetch.lock() = None;
        active
    }
}

impl NcmService {
    pub fn start_fm(
        &self,
        user: u64,
        revision: u64,
        options: FmOptions,
    ) -> Result<Ticket<()>, AppError> {
        options.validate()?;
        self.perform_with_intent(false, true, move |context| async move {
            require_user(&context, user)?;
            if context.revision != revision {
                return Err(AppError::Conflict("播放账号已变更".into()));
            }
            let tracks = fetch(&context, &options).await?;
            let first = tracks
                .front()
                .ok_or_else(|| AppError::NotFound("私人 FM 暂无可播放曲目".into()))?;
            let resolved = resolve(&context, first).await?;
            context
                .commit(move |state| {
                    state
                        .app_db
                        .set_heartbeat_user(None)
                        .map_err(AppError::Failed)?;
                    state.playback.heartbeat_user.store(0, Ordering::Release);
                    {
                        let player = state.player.lock();
                        player.cancel_preload();
                        player
                            .shared_state()
                            .queue_preload_disabled
                            .store(true, Ordering::Release);
                    }
                    {
                        let mut pool = state.online.radio.state.lock();
                        pool.generation = pool.generation.wrapping_add(1);
                        pool.user = Some(user);
                        pool.options = options;
                        pool.tracks = tracks;
                    }
                    // FM is active before loading: snapshot persistence must not overwrite the user's queue cursor.
                    let result = queue_state::load_public_path_for_playback(
                        state,
                        &resolved.stream_url,
                        true,
                        "personal_fm",
                    );
                    if result.is_err() {
                        exit(state);
                    }
                    state.changes.publish(&[Domain::Transport]);
                    result.map_err(AppError::Failed)?;
                    schedule_refill(state);
                    Ok(())
                })
                .await
        })
    }

    pub fn next_fm(&self, trash: bool) -> Result<Ticket<QueueStart>, AppError> {
        self.perform_with_intent(false, true, move |context| async move {
            let (user, generation, current) = context
                .commit(|state| {
                    let pool = state.online.radio.state.lock();
                    let user = pool
                        .user
                        .ok_or_else(|| AppError::Conflict("私人 FM 已退出".into()))?;
                    Ok((
                        user,
                        pool.generation,
                        pool.tracks.front().and_then(|track| track.id.track()),
                    ))
                })
                .await?;
            require_user(&context, user)?;
            if trash {
                if let Some(song_id) = current {
                    let seconds = context
                        .state
                        .player
                        .lock()
                        .shared_state()
                        .current_time_secs();
                    let service = NcmService::new(AppServices::from_state(&context.state));
                    let request = PersonalFmTrashRequest {
                        user_id: user,
                        song_id,
                        played_secs: Some(seconds),
                    };
                    let revision = context.revision;
                    if let Err(error) = service.perform(true, move |context| async move {
                        if context.revision != revision {
                            return Err(AppError::Conflict("FM 账号已变更".into()));
                        }
                        if let Err(error) =
                            tracks::trash_ncm_personal_fm_track(&context, request).await
                        {
                            log::warn!("FM trash failed: {error}");
                        }
                        Ok(())
                    }) {
                        log::warn!("FM trash admission failed: {error}");
                    }
                }
            }
            // Fill intentionally drops the playback intent. Pause/seek may retire
            // this next-track load, but never its useful account-bound refill.
            let mut refill_context = context.clone();
            refill_context.playback_intent = None;
            fill(&refill_context, generation).await?;
            let candidate = context
                .commit(move |state| {
                    let pool = state.online.radio.state.lock();
                    check_pool(&pool, generation)?;
                    pool.tracks
                        .get(1)
                        .cloned()
                        .ok_or_else(|| AppError::NotFound("私人 FM 暂无后续曲目，请重试".into()))
                })
                .await?;
            let resolved = resolve(&context, &candidate).await?;
            context
                .commit(move |state| {
                    {
                        let pool = state.online.radio.state.lock();
                        check_pool(&pool, generation)?;
                        if pool.tracks.get(1).map(|track| track.id) != Some(candidate.id) {
                            return Err(AppError::Conflict("FM 曲目已切换".into()));
                        }
                    }
                    let (snapshot, _) = queue_state::load_public_path_for_playback(
                        state,
                        &resolved.stream_url,
                        true,
                        "personal_fm",
                    )
                    .map_err(AppError::Failed)?;
                    state.online.radio.state.lock().tracks.pop_front();
                    schedule_refill(state);
                    Ok(QueueStart {
                        snapshot,
                        from_preload: false,
                    })
                })
                .await
        })
    }
}

pub(crate) fn advance_on_end(state: &Arc<AppState>) {
    let generation = state.online.radio.state.lock().generation;
    let shared = state.player.lock().shared_state();
    let load = shared.load_generation.load(Ordering::Acquire);
    let owned = state.clone();
    let service = NcmService::new(AppServices::from_state(state));
    let ticket = service.next_fm(false);
    // Own the completion as well as admission; provider errors must reach the UI.
    let result = state.playback.jobs.spawn_drain(async move {
        let result = match ticket {
            Ok(ticket) => ticket.result().await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            if matches!(
                error,
                AppError::Conflict(_) | AppError::Cancelled | AppError::Closing
            ) {
                return Ok(());
            }
            log::warn!("FM automatic next failed: {error}");
            let commit = owned.clone();
            owned
                .control
                .submit_wait(move || {
                    let pool = commit.online.radio.state.lock();
                    if check_pool(&pool, generation).is_ok()
                        && shared.load_generation.load(Ordering::Acquire) == load
                    {
                        crate::application::events::publish(
                            &commit,
                            crate::application::messages::Event::LoadError(error.to_string()),
                        );
                    }
                    Ok(())
                })
                .await?
                .result()
                .await?;
        }
        Ok(())
    });
    if let Err(error) = result {
        log::warn!("FM automatic next admission failed: {error}");
    }
}

fn check_pool(pool: &Pool, generation: u64) -> Result<(), AppError> {
    if pool.user.is_none() || pool.generation != generation {
        Err(AppError::Conflict("私人 FM 已变更".into()))
    } else {
        Ok(())
    }
}

async fn resolve(context: &RequestContext, entry: &Entry) -> Result<ResolvedNcmTrack, AppError> {
    let song_id = entry
        .id
        .track()
        .ok_or_else(|| AppError::Upstream("FM 歌曲缺少标识".into()))?;
    resolution::resolve(
        context,
        ResolveNcmTrackRequest {
            song_id,
            level: None,
            failed_source: None,
            source_page_url: format!("https://music.163.com/song?id={}", song_id.local()),
            title: Some(entry.name.clone()),
            artist: Some(entry.artist.clone()),
            album: Some(entry.album.clone()),
            duration_secs: Some(entry.duration),
            artwork_url: entry.cover.clone(),
        },
        false,
    )
    .await
}

async fn fetch(context: &RequestContext, options: &FmOptions) -> Result<VecDeque<Entry>, AppError> {
    let query = Query::new()
        .cookie(context.cookie.as_deref().unwrap_or_default())
        .param("mode", options.mode.key())
        .param("submode", options.submode.as_deref().unwrap_or_default())
        .param("limit", "3");
    let body = checked(context.client.personal_fm_mode(&query).await?)?;
    let rows = body["data"]
        .as_array()
        .ok_or_else(|| AppError::Upstream("FM 响应缺少曲目列表".into()))?;
    let mut seen = std::collections::HashSet::new();
    Ok(rows
        .iter()
        .filter_map(|row| browse::entry(row, Kind::Song))
        .filter(|track| seen.insert(track.id))
        .take(3)
        .collect())
}

async fn fill(context: &RequestContext, generation: u64) -> Result<(), AppError> {
    fill_with(context, generation, |options| async move {
        fetch(context, &options).await
    })
    .await
}

async fn fill_with<F, Fut>(
    context: &RequestContext,
    generation: u64,
    send: F,
) -> Result<(), AppError>
where
    F: FnOnce(FmOptions) -> Fut,
    Fut: Future<Output = Result<VecDeque<Entry>, AppError>>,
{
    let _lock = context.state.online.radio.fetch.lock().await;
    let options = context
        .commit(move |state| {
            let pool = state.online.radio.state.lock();
            check_pool(&pool, generation)?;
            Ok((pool.tracks.len() <= 1).then(|| pool.options.clone()))
        })
        .await?;
    let Some(options) = options else {
        return Ok(());
    };
    let fresh = send(options).await?;
    context
        .commit(move |state| {
            let mut pool = state.online.radio.state.lock();
            check_pool(&pool, generation)?;
            for track in fresh {
                if pool.tracks.len() == 4 {
                    break;
                }
                if !pool.tracks.iter().any(|item| item.id == track.id) {
                    pool.tracks.push_back(track);
                }
            }
            Ok(())
        })
        .await
}

struct RefillLease {
    state: Arc<AppState>,
    generation: u64,
}
impl Drop for RefillLease {
    fn drop(&mut self) {
        let mut pending = self.state.online.radio.prefetch.lock();
        if *pending == Some(self.generation) {
            *pending = None;
        }
    }
}

pub(crate) fn schedule_refill(state: &Arc<AppState>) {
    let generation = {
        let pool = state.online.radio.state.lock();
        if pool.user.is_none() || pool.tracks.len() > 1 {
            return;
        }
        pool.generation
    };
    {
        let mut pending = state.online.radio.prefetch.lock();
        if pending.is_some() {
            return;
        }
        *pending = Some(generation);
    }
    let lease = RefillLease {
        state: state.clone(),
        generation,
    };
    let result =
        NcmService::new(AppServices::from_state(state)).perform(false, move |context| async move {
            let _lease = lease;
            if let Err(error) = fill(&context, generation).await {
                log::warn!("FM refill failed: {error}");
            }
            Ok(())
        });
    if let Err(error) = result {
        log::warn!("FM refill admission failed: {error}");
    }
}

pub(crate) fn exit(state: &Arc<AppState>) {
    if state.online.radio.exit() {
        state.playback.intent.fetch_add(1, Ordering::AcqRel);
        {
            let player = state.player.lock();
            player.cancel_preload();
            player
                .shared_state()
                .queue_preload_disabled
                .store(false, Ordering::Release);
        }
        state.changes.publish(&[Domain::Transport]);
    }
}

#[cfg(test)]
mod tests;
