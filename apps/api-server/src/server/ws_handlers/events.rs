//! Application event projection, authoritative snapshots and bounded lag recovery.
use super::session::{Delivery, Frame};
use crate::server::ws_events;
use sumi_application::{
    application::{messages::Event, AppError, AppServices},
    audio_settings::AudioSettingsSnapshot,
};
use tokio::sync::{broadcast, watch};

pub(super) struct ApplicationEvents {
    services: AppServices,
    receiver: broadcast::Receiver<Event>,
    settings: watch::Receiver<AudioSettingsSnapshot>,
}

pub(super) struct Update {
    pub frames: Vec<Frame>,
    pub reset_preload: bool,
}

impl ApplicationEvents {
    pub fn subscribe(services: AppServices) -> Result<Self, AppError> {
        // Subscribe before reading the initial settings snapshot.
        let receiver = services.playback().events()?;
        let settings = services.settings().subscribe()?;
        Ok(Self {
            services,
            receiver,
            settings,
        })
    }

    pub async fn recv(&mut self) -> Result<Event, broadcast::error::RecvError> {
        self.receiver.recv().await
    }

    pub fn settings_frame(&self) -> Frame {
        Frame::event(ws_events::audio_settings_changed(&self.settings.borrow()))
    }

    pub async fn project(
        &mut self,
        receipt: Result<Event, broadcast::error::RecvError>,
    ) -> Result<Option<Update>, AppError> {
        let event = match receipt {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Closed) => return Ok(None),
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                log::warn!("WebSocket client skipped {skipped} backend event(s)");
                if !discard_backlog(&mut self.receiver) {
                    return Ok(None);
                }
                return self.recover().await.map(Some);
            }
        };
        if matches!(event, Event::PreloadReset) {
            return Ok(Some(Update {
                frames: Vec::new(),
                reset_preload: true,
            }));
        }
        let delivery = matches!(event, Event::Position { .. }).then_some(Delivery::Position);
        let payload = match event {
            Event::TrackChanged(_) => Some(self.current_track().await?),
            event => ws_events::from_application(&event),
        };
        Ok(Some(Update {
            frames: payload
                .map(|payload| Frame { payload, delivery })
                .into_iter()
                .collect(),
            reset_preload: false,
        }))
    }

    async fn current_track(&self) -> Result<serde_json::Value, AppError> {
        let snapshot = self.services.playback().snapshot()?.result().await?;
        Ok(ws_events::track_changed(
            &snapshot,
            snapshot.file_path.clone(),
            snapshot.duration,
        ))
    }

    async fn recover(&self) -> Result<Update, AppError> {
        let track = self.current_track().await?;
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        Ok(Update {
            frames: vec![
                Frame::event(track),
                Frame::event(ws_events::queue_updated()),
                Frame::event(ws_events::playback_history_updated(timestamp)),
                Frame::event(ws_events::local_likes_updated()),
                self.settings_frame(),
            ],
            reset_preload: true,
        })
    }
}

fn discard_backlog(receiver: &mut broadcast::Receiver<Event>) -> bool {
    const MAX_LAGGED_DRAIN: usize = 256;
    // A fixed bound drops the backlog present at recovery start, even under a busy publisher.
    for _ in 0..receiver.len().min(MAX_LAGGED_DRAIN) {
        match receiver.try_recv() {
            Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(broadcast::error::TryRecvError::Empty) => break,
            Err(broadcast::error::TryRecvError::Closed) => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lag_recovery_drains_only_a_bounded_backlog_and_keeps_new_events() {
        let (sender, mut receiver) = broadcast::channel(512);
        for _ in 0..300 {
            sender.send(Event::PreloadReset).unwrap();
        }
        assert!(discard_backlog(&mut receiver));
        assert_eq!(receiver.len(), 44);
        sender.send(Event::QueueUpdated).unwrap();
        for _ in 0..44 {
            receiver.try_recv().unwrap();
        }
        assert!(matches!(receiver.try_recv(), Ok(Event::QueueUpdated)));
    }
}
