use crate::service_adapter::{Client, state::Playback};
use gpui_kit::{Context, Task};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Completion {
    pub request: u64,
    pub succeeded: bool,
}

#[derive(Clone, Debug)]
struct Pending {
    request: u64,
    position: f64,
    seek_revision: u64,
    queue_entry_id: Option<i64>,
    track_id: Option<sumi_application::TrackId>,
    file_path: Option<String>,
    accepted: bool,
}

impl Pending {
    fn new(request: u64, position: f64, playback: &Playback) -> Self {
        Self {
            request,
            position,
            seek_revision: playback.seek_revision,
            queue_entry_id: playback.current_queue_entry_id,
            track_id: playback.track_id,
            file_path: playback.file_path.clone(),
            accepted: false,
        }
    }

    fn matches_track(&self, playback: &Playback) -> bool {
        if let (Some(entry_id), Some(current_entry_id)) =
            (self.queue_entry_id, playback.current_queue_entry_id)
        {
            return entry_id == current_entry_id;
        }
        if let (Some(track_id), Some(current_track_id)) = (self.track_id, playback.track_id) {
            return track_id == current_track_id;
        }
        self.file_path == playback.file_path
    }

    fn applied(&self, playback: &Playback) -> bool {
        self.accepted
            && playback.seek_revision != self.seek_revision
            && (playback.position - self.position).abs() <= 0.1
    }

    fn ratio(&self, duration: f64) -> f32 {
        if duration > 0. {
            (self.position / duration).clamp(0., 1.) as f32
        } else {
            0.
        }
    }

    fn synchronize(&mut self, playback: &Playback, completion: Option<Completion>) -> bool {
        if !self.matches_track(playback) {
            return true;
        }
        if let Some(completion) = completion.filter(|value| value.request == self.request) {
            if !completion.succeeded {
                return true;
            }
            self.accepted = true;
        }
        self.applied(playback)
    }
}

pub(crate) struct SeekState {
    playback: Arc<Playback>,
    pending: Option<Pending>,
    client: Arc<Client>,
    _updates: Task<()>,
}

impl SeekState {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client.updates.subscribe(crate::updates::PLAYBACK);
        let playback = client.state.snapshot().playback.clone();
        let source = client.clone();
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                let playback = source.state.snapshot().playback.clone();
                let completion = source.seek_completion().map(|completion| Completion {
                    request: completion.request,
                    succeeded: completion.succeeded,
                });
                if this
                    .update(cx, |this, cx| {
                        this.playback = playback.clone();
                        if this.synchronize(&playback, completion) {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            playback,
            pending: None,
            client,
            _updates: task,
        }
    }

    pub fn request(&mut self, position: f64, playback: &Playback) -> u64 {
        let request = self.client.next_seek_request();
        self.pending = Some(Pending::new(request, position, playback));
        request
    }

    pub fn is_pending(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.matches_track(&self.playback))
    }

    pub fn playback(&self) -> &Playback {
        &self.playback
    }

    pub fn ratio(&self, now: std::time::Instant) -> f32 {
        self.pending
            .as_ref()
            .filter(|pending| pending.matches_track(&self.playback))
            .map_or_else(
                || {
                    if self.playback.duration > 0. {
                        (self.playback.at(now) / self.playback.duration).clamp(0., 1.) as f32
                    } else {
                        0.
                    }
                },
                |pending| pending.ratio(self.playback.duration),
            )
    }

    fn synchronize(&mut self, playback: &Playback, completion: Option<Completion>) -> bool {
        let Some(pending) = self.pending.as_mut() else {
            return false;
        };
        if pending.synchronize(playback, completion) {
            self.pending = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{Completion, Pending};
    use crate::service_adapter::state::Playback;

    #[test]
    fn pending_seek_requires_successful_application_for_the_same_track() {
        let playback = Playback {
            position: 10.,
            duration: 100.,
            seek_revision: 4,
            current_queue_entry_id: Some(7),
            file_path: Some("track.flac".into()),
            ..Playback::default()
        };
        let mut pending = Pending::new(11, 60., &playback);

        let requested_but_not_applied = Playback {
            seek_revision: 5,
            ..playback.clone()
        };
        assert!(!pending.applied(&requested_but_not_applied));

        assert!(!pending.synchronize(
            &requested_but_not_applied,
            Some(Completion {
                request: 11,
                succeeded: true,
            }),
        ));
        let applied = Playback {
            position: 60.05,
            seek_revision: 5,
            ..playback.clone()
        };
        assert!(pending.synchronize(&applied, None));

        let mut failed = Pending::new(12, 70., &playback);
        assert!(!failed.synchronize(
            &playback,
            Some(Completion {
                request: 11,
                succeeded: false,
            }),
        ));
        assert!(failed.synchronize(
            &playback,
            Some(Completion {
                request: 12,
                succeeded: false,
            }),
        ));
    }

    #[test]
    fn pending_ratio_is_stable_and_track_identity_uses_queue_occurrence() {
        let playback = Playback {
            duration: 200.,
            current_queue_entry_id: Some(7),
            ..Playback::default()
        };
        let pending = Pending::new(1, 80., &playback);
        assert_eq!(pending.ratio(playback.duration), 0.4);
        assert!(pending.matches_track(&playback));
        assert!(!pending.matches_track(&Playback {
            current_queue_entry_id: Some(8),
            ..playback
        }));
    }
}
