//! Authenticated HTTP and WebSocket control API for shared application services.
pub mod environment;
pub mod server;

pub use server::{run_server, ServerOptions};
