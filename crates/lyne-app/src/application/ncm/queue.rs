//! Queue provider identities first; resolve only the entry about to be consumed.
use super::{browse::Entry, native_operations::require_user, *};
use crate::app_database::{OnlineQueueTrack, QueueEntryInput, QueueEntryRecord, QueuePlacement};
use crate::application::playback::queue_state;

#[derive(Clone, Copy, Debug)]
pub enum QueueAction {
    Play(usize),
    Append,
    Next,
    BatchNext,
}

impl NcmService {
    pub fn queue_tracks(
        &self,
        user_id: Option<u64>,
        account_revision: u64,
        tracks: Vec<Entry>,
        action: QueueAction,
    ) -> Result<Ticket<()>, AppError> {
        self.perform_with_intent(
            false,
            matches!(action, QueueAction::Play(_)),
            move |context| async move {
                if let Some(user) = user_id {
                    require_user(&context, user)?;
                } else if context.user_id.is_some() {
                    return Err(AppError::Conflict("播放账号已变更".into()));
                }
                if context.revision != account_revision {
                    return Err(AppError::Conflict("播放账号已变更".into()));
                }
                let mut entries = inputs(user_id, tracks)?;
                if let QueueAction::Play(index) = action {
                    let entry = entries
                        .get_mut(index)
                        .ok_or_else(|| AppError::InvalidInput("播放位置超出列表".into()))?;
                    let online = entry
                        .online
                        .as_ref()
                        .ok_or_else(|| AppError::InvalidInput("缺少在线曲目标识".into()))?;
                    entry.source_path = resolution::resolve(&context, request(online), false)
                        .await?
                        .stream_url;
                }
                context
                    .commit(move |state| {
                        match action {
                            QueueAction::Play(index) => {
                                let inserted = state
                                    .app_db
                                    .replace_online_queue("active", &entries, None)
                                    .map_err(AppError::Failed)?;
                                queue_state::queue_order_changed(state);
                                let entry = state
                                    .app_db
                                    .queue_entry_by_id("active", inserted[index])
                                    .map_err(AppError::Failed)?
                                    .ok_or_else(|| AppError::NotFound("播放列表为空".into()))?;
                                queue_state::load_queue_entry_for_playback(state, entry, true)
                                    .map_err(AppError::Failed)?;
                            }
                            QueueAction::Append | QueueAction::Next | QueueAction::BatchNext => {
                                let base = state.changes.snapshot().queue;
                                let result =
                                    if matches!(action, QueueAction::Next | QueueAction::BatchNext)
                                    {
                                        state.app_db.insert_or_move_queue_entries_next_with_sources(
                                            "active",
                                            &entries,
                                            matches!(action, QueueAction::Next)
                                                && entries.len() == 1,
                                        )
                                    } else {
                                        state.app_db.insert_queue_entries_with_sources(
                                            "active",
                                            &entries,
                                            QueuePlacement::End,
                                        )
                                    }
                                    .map_err(AppError::Failed)?;
                                crate::application::queue::queue_order_changed_for_entries(
                                    state,
                                    base,
                                    &result.entry_ids,
                                    result.projection_requires_reload,
                                );
                            }
                        }
                        Ok(())
                    })
                    .await
            },
        )
    }

    pub(crate) fn prepare_queue_entry(
        &self,
        entry: QueueEntryRecord,
        intent: u64,
    ) -> Result<Ticket<QueueEntryRecord>, AppError> {
        self.perform(false, move |mut context| async move {
            context.playback_intent = Some(intent);
            if let Some(user) = entry.online_user_id {
                require_user(&context, user)?;
            }
            let song_id = entry
                .track_id
                .ok_or_else(|| AppError::InvalidInput("未解析的队列行缺少曲目标识".into()))?;
            let track = resolution::resolve(
                &context,
                ResolveNcmTrackRequest {
                    song_id,
                    failed_source: None,
                    level: None,
                    source_page_url: format!("https://music.163.com/song?id={}", song_id.local()),
                    title: entry.title.clone(),
                    artist: entry.artist.clone(),
                    album: entry.album.clone(),
                    duration_secs: entry.duration_secs,
                    artwork_url: entry.external_artwork_url.clone(),
                },
                false,
            )
            .await?;
            context
                .commit(move |state| {
                    if !state
                        .app_db
                        .refresh_queue_entry_source(
                            "active",
                            entry.entry_id,
                            &entry.source_path,
                            &track.stream_url,
                        )
                        .map_err(AppError::Failed)?
                    {
                        return Err(AppError::Conflict("队列已变更".into()));
                    }
                    state.changes.publish(&[Domain::Queue]);
                    state
                        .app_db
                        .queue_entry_by_id("active", entry.entry_id)
                        .map_err(AppError::Failed)?
                        .ok_or_else(|| AppError::NotFound("队列项已移除".into()))
                })
                .await
        })
    }
}

pub(super) fn inputs(
    user_id: Option<u64>,
    tracks: Vec<Entry>,
) -> Result<Vec<QueueEntryInput>, AppError> {
    if tracks.is_empty() || tracks.len() > 10_000 {
        return Err(AppError::InvalidInput("播放列表为空或超过 10000 首".into()));
    }
    tracks
        .into_iter()
        .map(|track| {
            let track_id = track
                .id
                .track()
                .filter(|id| id.ncm().is_some())
                .ok_or_else(|| AppError::InvalidInput("列表包含非网易云曲目".into()))?;
            Ok(QueueEntryInput {
                source_path: String::new(),
                source_key: None,
                infer_source_key: false,
                online: Some(OnlineQueueTrack {
                    track_id,
                    user_id,
                    title: track.name,
                    artist: track.artist,
                    album: track.album,
                    duration_secs: track.duration,
                    artwork_url: track.cover,
                }),
            })
        })
        .collect()
}

pub(super) fn request(track: &OnlineQueueTrack) -> ResolveNcmTrackRequest {
    ResolveNcmTrackRequest {
        song_id: track.track_id,
        failed_source: None,
        level: None,
        source_page_url: format!("https://music.163.com/song?id={}", track.track_id.local()),
        title: Some(track.title.clone()),
        artist: Some(track.artist.clone()),
        album: Some(track.album.clone()),
        duration_secs: Some(track.duration_secs),
        artwork_url: track.artwork_url.clone(),
    }
}
