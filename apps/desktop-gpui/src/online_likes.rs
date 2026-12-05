//! Account-bound likes shared by all online rows and player surfaces.
//! Reads and mutations are ordered; changing account invalidates pending publication.
use crate::assets::Icon;
use crate::updates::{self, Updates};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
};
use sumi_application::{
    TrackId,
    application::{
        AppServices,
        ncm::{native_operations::AccountLikes, types::NcmAccountIdentity},
    },
};

#[derive(Clone, Default)]
pub struct Snapshot {
    pub user: Option<u64>,
    pub ordered: Vec<TrackId>,
    pub members: HashSet<TrackId>,
    pub ready: bool,
    pub revision: u64,
    pub account_revision: u64,
}
#[derive(Clone, Copy)]
enum Job {
    Refresh,
    Toggle(TrackId),
}
#[derive(Default)]
struct State {
    snapshot: Arc<Snapshot>,
    pending: VecDeque<Job>,
}

#[derive(Clone)]
pub struct OnlineLikes {
    state: Arc<Mutex<State>>,
    wake: SyncSender<()>,
    updates: Updates,
}
impl OnlineLikes {
    pub fn start(
        app: AppServices,
        workers: &crate::workers::Workers,
        updates: Updates,
        stop: Arc<AtomicBool>,
        feedback: crate::feedback::Inbox,
    ) -> Result<Self> {
        let state = Arc::new(Mutex::new(State::default()));
        let (wake, receiver) = mpsc::sync_channel(1);
        let worker = state.clone();
        let events = updates.clone();
        let close_wake = wake.clone();
        let close_stop = stop.clone();
        workers.on_shutdown(move || {
            close_stop.store(true, Ordering::Release);
            let _ = close_wake.try_send(());
        });
        workers
            .spawn("sumi-online-likes", move || {
                while receiver.recv().is_ok() {
                    while !stop.load(Ordering::Acquire) {
                        let (job, previous) = {
                            let Ok(mut state) = worker.lock() else {
                                return;
                            };
                            let Some(job) = state.pending.pop_front() else {
                                break;
                            };
                            (job, state.snapshot.clone())
                        };
                        let Some(user) = previous.user else {
                            continue;
                        };
                        let result = run(&app, user, &previous, job);
                        let Ok(mut state) = worker.lock() else {
                            return;
                        };
                        if state.snapshot.account_revision != previous.account_revision
                            || state.snapshot.user != Some(user)
                        {
                            continue;
                        }
                        match result {
                            Ok(likes) => {
                                if previous.ready
                                    && previous.members == likes.members
                                    && previous.ordered == likes.ordered
                                {
                                    continue;
                                }
                                state.snapshot = Arc::new(Snapshot {
                                    user: Some(user),
                                    members: likes.members,
                                    ordered: likes.ordered,
                                    ready: true,
                                    revision: previous.revision + 1,
                                    account_revision: previous.account_revision,
                                })
                            }
                            Err(error) => {
                                feedback.report(crate::i18n::error(&error));
                            }
                        }
                        drop(state);
                        events.publish(updates::LIKES);
                    }
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                }
            })
            .context("Start online likes worker")?;
        Ok(Self {
            state,
            wake,
            updates,
        })
    }
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.state
            .lock()
            .map(|s| s.snapshot.clone())
            .unwrap_or_default()
    }
    pub fn set_account(&self, account: NcmAccountIdentity) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.snapshot.user == account.user_id
            && state.snapshot.account_revision == account.revision
        {
            return;
        }
        state.pending.clear();
        state.snapshot = Arc::new(Snapshot {
            user: account.user_id,
            account_revision: account.revision,
            revision: state.snapshot.revision + 1,
            ..Snapshot::default()
        });
        if account.user_id.is_some() {
            state.pending.push_back(Job::Refresh);
        }
        drop(state);
        self.updates.publish(updates::LIKES);
        let _ = self.wake.try_send(());
    }
    pub fn refresh(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.snapshot.user.is_some() && !state.pending.iter().any(|j| matches!(j, Job::Refresh))
        {
            state.pending.push_back(Job::Refresh);
        }
        let _ = self.wake.try_send(());
    }
    pub fn toggle(&self, user: u64, id: TrackId) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| {
            anyhow::anyhow!(crate::tm!(
                "online_likes.your_liked_list_is_temporarily_unavailable"
            ))
        })?;
        ensure!(
            state.snapshot.user == Some(user),
            crate::tr!("online_likes.the_account_changed_try_again")
        );
        ensure!(
            state.snapshot.ready,
            crate::tr!("likes.the_liked_list_has_not_loaded_yet_try_again_shortly")
        );
        ensure!(
            state.pending.len() < 32,
            crate::tr!("client.too_many_requests_try_again_shortly")
        );
        state.pending.push_back(Job::Toggle(id));
        let _ = self.wake.try_send(());
        Ok(())
    }
}
fn run(app: &AppServices, user: u64, previous: &Snapshot, job: Job) -> Result<AccountLikes> {
    let account = (user, previous.account_revision);
    match job {
        Job::Refresh => Ok(app
            .ncm_playlists()
            .account_likes(account)?
            .blocking_result()?),
        Job::Toggle(id) => {
            ensure!(
                previous.ready,
                crate::tr!("likes.the_liked_list_has_not_loaded_yet_try_again_shortly")
            );
            let liked = !previous.members.contains(&id);
            app.ncm_cloud()
                .set_online_liked(account, id, liked)?
                .blocking_result()?;
            let mut members = previous.members.clone();
            let mut ordered = previous.ordered.clone();
            if liked {
                members.insert(id);
            } else {
                members.remove(&id);
                ordered.retain(|track| *track != id);
            }
            Ok(AccountLikes { members, ordered })
        }
    }
}
pub fn button(
    id: impl Into<gpui_kit::ElementId>,
    client: &Arc<crate::service_adapter::Client>,
    song: TrackId,
    edge: f32,
    glyph: f32,
    ink: u32,
) -> crate::controls::ActionButton {
    let snapshot = client.online_likes.snapshot();
    let liked = snapshot.members.contains(&song);
    let user = snapshot.user;
    let client = client.clone();
    crate::theme::circle(
        id,
        if liked { "assets.liked" } else { "assets.like" },
        if liked {
            Icon::HeartFilled
        } else {
            Icon::Heart
        },
        edge,
        ink,
    )
    .glyph(glyph)
    .on_click(move |_, _, cx| {
        cx.stop_propagation();
        let result = user
            .context(crate::tm!("actions.sign_in_to_your_music_service_first"))
            .and_then(|user| client.online_likes.toggle(user, song));
        if let Err(error) = result {
            crate::feedback::show(crate::i18n::error(&error), true, cx);
        }
    })
}
