// In-domain facade: every playback handler's `pub(super)` items are flattened
// here so `routes.rs` can reference them as `super::<handler>` in one place.
#[path = "playback/automix_handlers.rs"]
mod automix_handlers;
#[path = "playback/device_config.rs"]
mod device_config;
#[path = "playback/library_domain_handlers.rs"]
mod library_domain_handlers;
#[path = "playback/likes_handlers.rs"]
mod likes_handlers;
#[path = "playback/loudness_handlers.rs"]
mod loudness_handlers;
#[path = "playback/media_assets.rs"]
mod media_assets;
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
use automix_handlers::*;
use device_config::*;
use library_domain_handlers::*;
use likes_handlers::*;
use loudness_handlers::*;
use media_assets::*;
use playlist_handlers::*;
use queue_handlers::*;
use transport::*;

pub(crate) use routes::{configure_routes, HTTP_ROUTES};
