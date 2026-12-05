//! Cloud mutations share the catalogue's owner; the dialog retains only one page.
use super::*;
use crate::modal::FocusRestore;
use gpui_kit::component::input::InputEvent;
mod view;
use sumi_application::{TrackId, application::ncm::types::CloudMatchRequest};

pub(super) struct MatchDialog {
    source: CatalogTrack,
    input: Entity<InputState>,
    focus: FocusHandle,
    restore: FocusRestore,
    candidates: Vec<CatalogTrack>,
    selected: Option<usize>,
    searching: bool,
    searched: bool,
    error: Option<crate::i18n::Message>,
    unknown: bool,
    scroll: UniformListScrollHandle,
    _input: Subscription,
}

impl CloudView {
    pub(super) fn open_match(&mut self, id: TrackId, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_account(cx);
        if self.user.is_none()
            || self.mutation.is_some()
            || self.matching.open
            || !self.deletion.targets.is_empty()
        {
            return;
        }
        let Some(source) = self.tracks.iter().find(|entry| entry.id == id).cloned() else {
            return;
        };
        let input = cx.new(|cx| {
            crate::text_input::localized_state(
                "cloud.track_title_artist_or_netease_track_id",
                window,
                cx,
            )
        });
        input.update(cx, |input, cx| {
            input.set_value(source.title.clone(), window, cx)
        });
        let subscription = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.matching.lane.invalidate();
                if let Some(dialog) = &mut this.matching.dialog {
                    dialog.candidates.clear();
                    dialog.selected = None;
                    dialog.searching = false;
                    dialog.searched = false;
                    dialog.error = None;
                }
                cx.notify();
            }
        });
        let mut restore = FocusRestore::default();
        restore.capture(window, cx);
        window.focus(&input.focus_handle(cx), cx);
        self.matching.open = true;
        self.matching.dialog = Some(MatchDialog {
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
        self.end_match(cx);
        // Account/route handoff must not retain the old interactive surface.
        self.matching.dialog = None;
    }

    fn end_match(&mut self, cx: &mut Context<Self>) {
        self.matching.lane.invalidate();
        if !std::mem::replace(&mut self.matching.open, false) {
            return;
        }
        if let Some(dialog) = &mut self.matching.dialog {
            self.matching.exit.remember_owner(dialog.focus.clone());
            self.matching
                .exit
                .retain(std::mem::take(&mut dialog.restore));
            cx.notify();
        }
    }

    fn close_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mutation.is_some() {
            return;
        }
        self.end_match(cx);
        if let Some(focus) = self.matching.exit.take_focus(window, cx) {
            window.focus(&focus, cx);
        }
        self.refresh_providers(cx);
        if self.active && self.more {
            self.load_more(cx);
        }
    }

    fn search_match(&mut self, cx: &mut Context<Self>) {
        if !self.matching.open {
            return;
        }
        let Some(dialog) = &mut self.matching.dialog else {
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
        self.matching.lane.replace(query);
        self.pump_match(cx);
        cx.notify();
    }

    fn pump_match(&mut self, cx: &mut Context<Self>) {
        let Some((generation, query)) = self.matching.lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let account = self.user.map(|user| (user, self.account_revision));
        let work = cx
            .background_executor()
            .spawn(async move { candidates(&app, account, &query).await });
        self.matching.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.matching.task = None;
                if this.matching.lane.finish(generation)
                    && let Some(dialog) = &mut this.matching.dialog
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
                        Err(error) => dialog.error = Some(crate::i18n::error(&error)),
                    }
                    cx.notify();
                }
                this.pump_match(cx);
            });
        }));
    }

    fn submit_match(&mut self, cx: &mut Context<Self>) {
        if !self.matching.open {
            return;
        }
        self.sync_account(cx);
        if self.mutation.is_some() {
            return;
        }
        let Some(dialog) = &mut self.matching.dialog else {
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
        let Some(user) = self.user else {
            return;
        };
        let source = dialog.source.id;
        let target = target.id;
        let Ok(user_id) = i64::try_from(user) else {
            return;
        };
        let revision = self.account_revision;
        dialog.error = None;
        self.lane.invalidate();
        self.loading = false;
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            app.ncm_cloud()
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
                let current_account =
                    this.user == Some(user) && this.account_revision == revision;
                let confirmed = current_account && result.is_ok();
                if current_account {
                    match result {
                        Ok(()) => {
                            this.end_match(cx);
                            // Providers owns the reload, whether its event arrived
                            // before or after this receipt. Do not reload twice.
                            crate::feedback::show(crate::tm!("cloud.match_saved_refreshing_cloud_library"), false, cx);
                        }
                        Err(error) => {
                            if let Some(dialog) = &mut this.matching.dialog {
                                dialog.unknown = result_uncertain(&error);
                                dialog.error = Some(if dialog.unknown {
                                    crate::tr!("cloud.the_result_could_not_be_confirmed_close_this_dialog_and_refres")
                                        .into()
                                } else {
                                    crate::i18n::error(&error).context("cloud.matching_failed", "detail")
                                });
                            }
                        }
                    }
                }
                this.refresh_providers(cx);
                if !confirmed && this.active && !this.matching.open {
                    this.load_more(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

async fn candidates(
    app: &sumi_application::application::AppServices,
    account: Option<(u64, u64)>,
    query: &str,
) -> std::result::Result<Vec<CatalogTrack>, crate::i18n::Message> {
    if query.is_empty() || query.chars().count() > 256 {
        return Err(crate::tm!("cloud.enter_1_to_256_characters"));
    }
    if query.bytes().all(|c| c.is_ascii_digit()) {
        let id = query
            .parse::<u64>()
            .ok()
            .filter(|id| *id > 0 && *id <= i64::MAX as u64)
            .ok_or(crate::tm!("cloud.enter_a_valid_netease_track_id"))?;
        let account = account.ok_or(crate::tm!("cloud.sign_in_to_netease_music_first"))?;
        let entries = app
            .ncm_catalog()
            .account_song_details(account, vec![TrackId::Ncm(id)])
            .map_err(|error| crate::i18n::error(&error))?
            .result()
            .await
            .map_err(|error| crate::i18n::error(&error))?;
        if entries.is_empty() {
            return Err(crate::tm!("cloud.netease_track_not_found"));
        }
        Ok(entries)
    } else {
        Ok(app
            .ncm_catalog()
            .search_catalog(
                query.into(),
                sumi_application::application::ncm::browse::Kind::Song,
                0,
            )
            .map_err(|error| crate::i18n::error(&error))?
            .result()
            .await
            .map_err(|error| crate::i18n::error(&error))?
            .items
            .into_iter()
            .filter_map(|entry| match entry {
                sumi_application::application::catalog::CatalogEntry::Track(track) => Some(track),
                sumi_application::application::catalog::CatalogEntry::Collection(_) => None,
            })
            .take(50)
            .collect())
    }
}

fn result_uncertain(error: &sumi_application::application::AppError) -> bool {
    matches!(
        error,
        sumi_application::application::AppError::Timeout(_)
            | sumi_application::application::AppError::OutcomeUnknown(_)
            | sumi_application::application::AppError::WorkerTerminated(_)
            | sumi_application::application::AppError::Cancelled
            | sumi_application::application::AppError::Closing
            | sumi_application::application::AppError::Conflict(_)
    )
}
