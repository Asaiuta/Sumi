//! Account-bound likes shared by all online rows and player surfaces.
//! Reads and mutations are ordered; changing account invalidates pending publication.
use crate::updates::{self, Updates};
use anyhow::{Context, Result, ensure};
use lyne_app::{TrackId, application::AppServices};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
};

#[derive(Clone, Default)]
pub struct Snapshot {
    pub user: Option<u64>,
    pub ordered: Vec<TrackId>,
    pub members: HashSet<TrackId>,
    pub ready: bool,
    pub revision: u64,
}
#[derive(Clone, Copy)]
enum Job {
    Refresh,
    Toggle(TrackId),
}
#[derive(Default)]
struct State {
    generation: u64,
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
        playback: Arc<Mutex<crate::model::Playback>>,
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
            .spawn("lyne-online-likes", move || {
                while receiver.recv().is_ok() {
                    while !stop.load(Ordering::Acquire) {
                        let (job, generation, previous) = {
                            let Ok(mut state) = worker.lock() else {
                                return;
                            };
                            let Some(job) = state.pending.pop_front() else {
                                break;
                            };
                            (job, state.generation, state.snapshot.clone())
                        };
                        let Some(user) = previous.user else {
                            continue;
                        };
                        let result = run(&app, user, &previous, job);
                        let Ok(mut state) = worker.lock() else {
                            return;
                        };
                        if state.generation != generation {
                            continue;
                        }
                        match result {
                            Ok(ordered) => {
                                state.snapshot = Arc::new(Snapshot {
                                    user: Some(user),
                                    members: ordered.iter().copied().collect(),
                                    ordered,
                                    ready: true,
                                    revision: previous.revision + 1,
                                })
                            }
                            Err(error) => {
                                if let Ok(mut p) = playback.lock() {
                                    p.error = Some(crate::i18n::error(&error));
                                    p.revision += 1;
                                }
                                events.publish(updates::PLAYBACK);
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
    pub fn set_account(&self, user: Option<u64>) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.snapshot.user == user {
            return;
        }
        state.generation += 1;
        state.pending.clear();
        state.snapshot = Arc::new(Snapshot {
            user,
            revision: state.snapshot.revision + 1,
            ..Snapshot::default()
        });
        if user.is_some() {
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
    pub fn shutdown(&self) {
        let _ = self.wake.try_send(());
    }
}
fn run(app: &AppServices, user: u64, previous: &Snapshot, job: Job) -> Result<Vec<TrackId>> {
    match job {
        Job::Refresh => Ok(app.ncm().account_liked_ids(user)?.blocking_result()?),
        Job::Toggle(id) => {
            ensure!(
                previous.ready,
                crate::tr!("likes.the_liked_list_has_not_loaded_yet_try_again_shortly")
            );
            let liked = !previous.members.contains(&id);
            app.ncm()
                .set_online_liked(user, id, liked)?
                .blocking_result()?;
            let mut ids = previous.ordered.clone();
            if liked {
                ids.insert(0, id);
            } else {
                ids.retain(|i| *i != id);
            }
            Ok(ids)
        }
    }
}
pub fn button(
    id: impl Into<gpui_kit::ElementId>,
    client: &Arc<crate::client::Client>,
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
