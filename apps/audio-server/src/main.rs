//! Main Entry Point
//!
//! Standalone server binary for the Rust audio engine.
//!
//! Note: Zero-allocation audit for audio callback is handled in audio_thread.rs
//! by wrapping the callback with assert_no_alloc::assert_no_alloc().
//! We do NOT replace the global allocator here as it would crash env_logger
//! initialization during startup.

use sumi_app::{
    application::AppOptions,
    config::{EngineSettings, RuntimeServerConfig},
    runtime,
};

use sumi_audio_server::server;

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    let runtime_paths = runtime::RuntimePaths::resolve();
    // Parse command line args
    let args: Vec<String> = std::env::args().collect();
    let port = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse().ok())
        .unwrap_or(18083);

    let options = AppOptions {
        paths: runtime_paths,
        engine_defaults: EngineSettings::from_env_defaults(),
        limits: RuntimeServerConfig::from_env(),
        initialize_logging: true,
    };
    server::run_server(port, options).await
}
