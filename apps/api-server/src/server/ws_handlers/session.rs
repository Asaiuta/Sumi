//! One connection lifetime. Inbound ping/close handling runs alongside publication.
use super::{events::ApplicationEvents, telemetry::TelemetryFeed};
use actix_ws::{Message, MessageStream, Session};
use serde_json::Value;
use sumi_application::application::{playback::monitor::PlaybackMonitor, AppError, AppServices};

pub(super) enum Delivery {
    Position,
    Spectrum,
}

pub(super) struct Frame {
    pub payload: Value,
    pub delivery: Option<Delivery>,
}
impl Frame {
    pub fn event(payload: Value) -> Self {
        Self {
            payload,
            delivery: None,
        }
    }
}

pub(super) struct Connection {
    events: ApplicationEvents,
    telemetry: TelemetryFeed,
    monitor: PlaybackMonitor,
}

impl Connection {
    pub fn new(services: AppServices, spectrum: bool) -> Result<Self, AppError> {
        Ok(Self {
            monitor: services.playback().monitor()?,
            events: ApplicationEvents::subscribe(services)?,
            telemetry: TelemetryFeed::new(spectrum),
        })
    }

    pub async fn run(mut self, mut session: Session, incoming: MessageStream) {
        let receiver = receive(session.clone(), incoming);
        tokio::select! {
            _ = receiver => {},
            result = self.publish(&mut session) => {
                if let Err(error) = result {
                    log::warn!("WebSocket publication stopped: {error}");
                }
            }
        }
        let _ = session.close(None).await;
    }

    async fn publish(&mut self, session: &mut Session) -> Result<(), AppError> {
        if send(session, &self.monitor, [self.events.settings_frame()])
            .await
            .is_err()
        {
            return Ok(());
        }
        loop {
            let frames = tokio::select! {
                receipt = self.events.recv() => {
                    let Some(update) = self.events.project(receipt).await? else { return Ok(()); };
                    if update.reset_preload {
                        self.telemetry.reset_preload();
                    }
                    update.frames
                },
                _ = self.telemetry.tick() => self.telemetry.sample(&self.monitor)?,
            };
            if send(session, &self.monitor, frames).await.is_err() {
                return Ok(());
            }
        }
    }
}

async fn receive(mut session: Session, mut incoming: MessageStream) {
    while let Some(Ok(message)) = incoming.recv().await {
        match message {
            Message::Close(_) => return,
            Message::Ping(bytes) => {
                if session.pong(&bytes).await.is_err() {
                    return;
                }
            }
            _ => {}
        }
    }
}

async fn send(
    session: &mut Session,
    monitor: &PlaybackMonitor,
    frames: impl IntoIterator<Item = Frame>,
) -> Result<(), actix_ws::Closed> {
    for frame in frames {
        session.text(frame.payload.to_string()).await?;
        match frame.delivery {
            Some(Delivery::Position) => monitor.record_websocket_delivery(false),
            Some(Delivery::Spectrum) => monitor.record_websocket_delivery(true),
            None => {}
        }
    }
    Ok(())
}
