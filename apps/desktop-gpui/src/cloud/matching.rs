//! Cloud mutations share the catalogue's owner; the dialog retains only one page.
use super::*;
mod view;
use lyne_app::{
    TrackId,
    application::{AppError, ncm::types::CloudMatchRequest},
};

pub(super) struct MatchDialog {
    source: Entry,
    input: Entity<InputState>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    candidates: Vec<Entry>,
    selected: Option<usize>,
    searching: bool,
    searched: bool,
    error: Option<String>,
    unknown: bool,
    scroll: UniformListScrollHandle,
    _input: Subscription,
}

impl CloudView {
    pub(super) fn open_match(&mut self, id: TrackId, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_account(cx);
        if self.user.is_none()
            || self.mutation.is_some()
            || self.matching.is_some()
            || !self.confirm.is_empty()
        {
            return;
        }
        let Some(source) = self
            .tracks
            .iter()
            .find(|entry| entry.id.track() == Some(id))
            .cloned()
        else {
            return;
        };
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入歌名、歌手或网易云歌曲 ID"));
        input.update(cx, |input, cx| {
            input.set_value(source.name.clone(), window, cx)
        });
        let subscription = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.match_lane.invalidate();
                if let Some(dialog) = &mut this.matching {
                    dialog.candidates.clear();
                    dialog.selected = None;
                    dialog.searching = false;
                    dialog.searched = false;
                    dialog.error = None;
                }
                cx.notify();
            }
        });
        let restore = window.focused(cx);
        window.focus(&input.focus_handle(cx), cx);
        self.matching = Some(MatchDialog {
            source,
            input,
            focus: cx.focus_handle(),
            restore,
            candidates: Vec::new(),
            selected: None,
            searching: false,
            searched: false,
            error: None,
            unknown: false,
            scroll: UniformListScrollHandle::new(),
            _input: subscription,
        });
        cx.notify();
    }

    pub(super) fn dismiss_match(&mut self, cx: &mut Context<Self>) {
        self.match_lane.invalidate();
        if let Some(dialog) = self.matching.take() {
            self.match_restore = dialog.restore;
            cx.notify();
        }
    }

    fn close_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mutation.is_some() {
            return;
        }
        self.dismiss_match(cx);
        if let Some(focus) = self.match_restore.take() {
            window.focus(&focus, cx);
        }
        self.refresh_providers(cx);
        if self.active && self.more {
            self.load_more(cx);
        }
    }

    fn search_match(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.matching else {
            return;
        };
        let query = dialog.input.read(cx).value().trim().to_owned();
        if self.mutation.is_some() || dialog.searching || dialog.unknown || query.is_empty() {
            return;
        }
        dialog.searching = true;
        dialog.searched = true;
        dialog.selected = None;
        dialog.candidates.clear();
        dialog.error = None;
        self.match_lane.replace(query);
        self.pump_match(cx);
        cx.notify();
    }

    fn pump_match(&mut self, cx: &mut Context<Self>) {
        let Some((generation, query)) = self.match_lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let user = self.user;
        let work = cx
            .background_executor()
            .spawn(async move { candidates(&app, user, &query).await });
        self.match_task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.match_task = None;
                if this.match_lane.finish(generation)
                    && let Some(dialog) = &mut this.matching
                {
                    dialog.searching = false;
                    match result {
                        Ok(entries) => {
                            let mut seen = HashSet::with_capacity(entries.len());
                            dialog.candidates = entries
                                .into_iter()
                                .filter(|entry| {
                                    entry.id != dialog.source.id && seen.insert(entry.id)
                                })
                                .collect();
                            dialog.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        }
                        Err(error) => dialog.error = Some(error.to_string()),
                    }
                    cx.notify();
                }
                this.pump_match(cx);
            });
        }));
    }

    fn submit_match(&mut self, cx: &mut Context<Self>) {
        self.sync_account(cx);
        if self.mutation.is_some() {
            return;
        }
        let Some(dialog) = &mut self.matching else {
            return;
        };
        if dialog.unknown || dialog.searching {
            return;
        }
        let Some(target) = dialog
            .selected
            .and_then(|index| dialog.candidates.get(index))
        else {
            return;
        };
        let Some((user, source, target)) = self
            .user
            .zip(dialog.source.id.track())
            .zip(target.id.track())
            .map(|((user, source), target)| (user, source, target))
        else {
            return;
        };
        let Ok(user_id) = i64::try_from(user) else {
            return;
        };
        let revision = self.account_revision;
        dialog.error = None;
        self.lane.invalidate();
        self.loading = false;
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            app.ncm()
                .match_cloud_track(CloudMatchRequest {
                    account_revision: Some(revision),
                    user_id,
                    song_id: source,
                    adjust_song_id: target,
                })?
                .result()
                .await
        });
        self.mutation = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.mutation = None;
                let confirmed =
                    result.is_ok() && this.user == Some(user) && this.account_revision == revision;
                if this.user == Some(user) && this.account_revision == revision {
                    match result {
                        Ok(()) => {
                            this.dismiss_match(cx);
                            // Providers owns the reload, whether its event arrived
                            // before or after this receipt. Do not reload twice.
                            crate::feedback::show("匹配成功，正在刷新云盘", false, cx);
                        }
                        Err(error) => {
                            if let Some(dialog) = &mut this.matching {
                                dialog.unknown = result_uncertain(&error);
                                dialog.error = Some(if dialog.unknown {
                                    "无法确认匹配结果，请关闭后刷新云盘核对，再决定是否重试。"
                                        .into()
                                } else {
                                    let detail = match &error {
                                        AppError::Upstream(message)
                                        | AppError::Unauthorized(message)
                                        | AppError::RateLimited(message) => message.clone(),
                                        _ => error.to_string(),
                                    };
                                    format!("匹配失败：{detail}")
                                });
                            }
                        }
                    }
                }
                this.refresh_providers(cx);
                if !confirmed && this.active && this.matching.is_none() {
                    this.load_more(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

async fn candidates(
    app: &lyne_app::application::AppServices,
    user: Option<u64>,
    query: &str,
) -> Result<Vec<Entry>, AppError> {
    if query.is_empty() || query.chars().count() > 256 {
        return Err(AppError::InvalidInput(
            "搜索内容应为 1 至 256 个字符".into(),
        ));
    }
    if query.bytes().all(|c| c.is_ascii_digit()) {
        let id = query
            .parse::<u64>()
            .ok()
            .filter(|id| *id > 0 && *id <= i64::MAX as u64)
            .ok_or_else(|| AppError::InvalidInput("请输入有效的网易云歌曲 ID".into()))?;
        let user = user.ok_or_else(|| AppError::Unauthorized("请先登录网易云音乐".into()))?;
        let entries = app
            .ncm()
            .account_song_details(user, vec![TrackId::Ncm(id)])?
            .result()
            .await?;
        if entries.is_empty() {
            return Err(AppError::NotFound("网易云歌曲".into()));
        }
        Ok(entries.into_iter().map(Into::into).collect())
    } else {
        Ok(app
            .ncm()
            .search_catalog(
                query.into(),
                lyne_app::application::ncm::browse::Kind::Song,
                0,
            )?
            .result()
            .await?
            .items
            .into_iter()
            .take(50)
            .map(Into::into)
            .collect())
    }
}

fn result_uncertain(error: &AppError) -> bool {
    matches!(
        error,
        AppError::Timeout(_)
            | AppError::Failed(_)
            | AppError::Cancelled
            | AppError::Closing
            | AppError::Conflict(_)
    )
}
