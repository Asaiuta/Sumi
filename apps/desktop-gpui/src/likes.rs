//! One ordered local-collection lane shared by rows, player and the liked page.
//! Reads cannot overtake writes; repeated clicks resolve against the last
//! acknowledged state, and failures preserve the visible collection.
use crate::{
    model::Playback,
    updates::{self, Updates},
};
use anyhow::{Context, Result};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
};
use sumi_app::application::AppServices;

#[derive(Default)]
pub struct Snapshot {
    pub ordered: Vec<String>,
    pub members: HashSet<String>,
    pub ready: bool,
    pub error: Option<crate::i18n::Message>,
    pub revision: u64,
}

enum Job {
    Refresh,
    Toggle(String),
    Stop,
}

#[derive(Clone)]
pub struct Likes {
    snapshot: Arc<Mutex<Arc<Snapshot>>>,
    sender: SyncSender<Job>,
    refresh_pending: Arc<AtomicBool>,
}

impl Likes {
    pub fn start(
        app: AppServices,
        workers: &crate::workers::Workers,
        updates: Updates,
        stop: Arc<AtomicBool>,
        playback: Arc<Mutex<Playback>>,
    ) -> Result<Self> {
        let snapshot = Arc::new(Mutex::new(Arc::new(Snapshot::default())));
        let refresh_pending = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::sync_channel(32);
        let state = snapshot.clone();
        let pending = refresh_pending.clone();
        let close_sender = sender.clone();
        let close_stop = stop.clone();
        workers.on_shutdown(move || {
            close_stop.store(true, Ordering::Release);
            let _ = close_sender.try_send(Job::Stop);
        });
        workers
            .spawn("sumi-local-likes", move || {
                while let Ok(job) = receiver.recv() {
                    if matches!(job, Job::Stop) || stop.load(Ordering::Acquire) {
                        break;
                    }
                    let previous = match state.lock() {
                        Ok(s) => s.clone(),
                        Err(_) => break,
                    };
                    let result = (|| -> Result<Vec<String>> {
                        let ticket = match job {
                            Job::Refresh => {
                                pending.store(false, Ordering::Release);
                                app.library().likes()?
                            }
                            Job::Toggle(id) => {
                                anyhow::ensure!(
                                    previous.ready,
                                    crate::tr!(
                                        "likes.the_liked_list_has_not_loaded_yet_try_again_shortly"
                                    )
                                );
                                let liked = !previous.members.contains(&id);
                                app.library().set_liked(id, liked)?
                            }
                            Job::Stop => unreachable!(),
                        };
                        Ok(ticket.blocking_result()?)
                    })();
                    let mut next = Snapshot {
                        revision: previous.revision + 1,
                        ..Snapshot::default()
                    };
                    match result {
                        Ok(ids) => {
                            next.ready = true;
                            next.members = ids.iter().cloned().collect();
                            next.ordered = ids;
                        }
                        Err(error) => {
                            next.ready = previous.ready;
                            next.members = previous.members.clone();
                            next.ordered = previous.ordered.clone();
                            next.error = Some(crate::i18n::error(&error));
                            if let Ok(mut player) = playback.lock() {
                                player.error = next.error.clone();
                                player.revision += 1;
                            }
                            updates.publish(updates::PLAYBACK);
                        }
                    }
                    if let Ok(mut state) = state.lock() {
                        *state = Arc::new(next);
                    }
                    updates.publish(updates::LIKES);
                }
            })
            .context("Start local likes worker")?;
        let likes = Self {
            snapshot,
            sender,
            refresh_pending,
        };
        likes.refresh();
        Ok(likes)
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.snapshot.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn refresh(&self) {
        if !self.refresh_pending.swap(true, Ordering::AcqRel)
            && self.sender.try_send(Job::Refresh).is_err()
        {
            self.refresh_pending.store(false, Ordering::Release);
        }
    }

    pub fn toggle(&self, media_id: String) -> Result<()> {
        self.sender
            .try_send(Job::Toggle(media_id))
            .map_err(|_| anyhow::anyhow!(crate::tm!("client.too_many_requests_try_again_shortly")))
    }

    pub fn shutdown(&self) {
        let _ = self.sender.try_send(Job::Stop);
    }
}

pub fn button(
    id: impl Into<gpui_kit::ElementId>,
    client: &Arc<crate::client::Client>,
    media_id: Option<&str>,
    edge: f32,
    glyph: f32,
    ink: u32,
) -> crate::controls::ActionButton {
    let snapshot = client.likes.snapshot();
    let liked = media_id.is_some_and(|id| snapshot.members.contains(id));
    let client = client.clone();
    let media_id = media_id.map(str::to_owned);
    crate::theme::circle(
        id,
        if liked { "assets.liked" } else { "assets.like" },
        edge,
        ink,
    )
    .glyph(glyph)
    .disabled(media_id.is_none() || !snapshot.ready)
    .on_click(move |_, _, cx| {
        cx.stop_propagation();
        if let Some(id) = &media_id
            && let Err(error) = client.likes.toggle(id.clone())
        {
            if let Ok(mut p) = client.playback.lock() {
                p.error = Some(crate::i18n::error(&error));
                p.revision += 1;
            }
            client.updates.publish(updates::PLAYBACK);
        }
    })
}

pub fn playback_id(playback: &Playback) -> Option<crate::selection::TrackRef> {
    if let Some(id) = playback.track_id {
        return Some(crate::selection::TrackRef::Online(id));
    }
    playback
        .file_path
        .as_deref()
        .filter(|path| !path.starts_with("http://") && !path.starts_with("https://"))
        .and(playback.media_id.as_deref())
        .map(|id| crate::selection::TrackRef::Local(id.to_owned()))
}

pub fn for_track(
    id: impl Into<gpui_kit::ElementId>,
    client: &Arc<crate::client::Client>,
    track: Option<crate::selection::TrackRef>,
    edge: f32,
    glyph: f32,
    ink: u32,
) -> crate::controls::ActionButton {
    match track {
        Some(crate::selection::TrackRef::Online(song)) => {
            crate::online_likes::button(id, client, song, edge, glyph, ink)
        }
        Some(crate::selection::TrackRef::Local(media)) => {
            button(id, client, Some(&media), edge, glyph, ink)
        }
        None => button(id, client, None, edge, glyph, ink),
    }
}
