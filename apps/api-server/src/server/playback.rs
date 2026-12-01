//! Playback route composition across transport, device, queue, and playlist handlers.
#[path = "playback/device_config.rs"]
mod device_config;
#[path = "playback/playlist_handlers.rs"]
mod playlist_handlers;
#[path = "playback/queue_handlers.rs"]
mod queue_handlers;
#[path = "playback/routes.rs"]
mod routes;
#[path = "playback/transport.rs"]
mod transport;
#[path = "playback/types.rs"]
mod types;
pub(crate) use routes::{configure_routes, HTTP_ROUTES};
