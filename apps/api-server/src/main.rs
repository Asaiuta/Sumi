//! Main Entry Point
//!
//! Standalone HTTP/WebSocket API host for shared application services.
//!
//! Note: Zero-allocation audit for audio callback is handled in audio_thread.rs
//! by wrapping the callback with assert_no_alloc::assert_no_alloc().
//! We do NOT replace the global allocator here as it would crash env_logger
//! initialization during startup.

use sumi_application::application::AppOptions;

use sumi_api_server::{
    environment::{self, ProcessEnvironment},
    run_server, ServerOptions,
};

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    environment::load_dotenv();
    let process_environment = ProcessEnvironment::capture();
    let runtime_paths = environment::runtime_paths(&process_environment);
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
        engine_defaults: environment::engine_defaults(&process_environment),
        limits: environment::runtime_limits(&process_environment),
        initialize_logging: true,
        webdav_fallback: environment::webdav_fallback(&process_environment),
    };
    run_server(
        ServerOptions::from_environment(port, &process_environment),
        options,
    )
    .await
}
