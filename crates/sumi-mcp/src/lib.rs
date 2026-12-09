//! MCP protocol adapter for application services.

mod http;
mod resources;
#[cfg(test)]
mod tests;
mod tools;

use std::{
    net::TcpListener,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

pub async fn serve(
    listener: TcpListener,
    services: sumi_application::application::AppServices,
    key: String,
    stop: CancellationToken,
) -> anyhow::Result<()> {
    let tools = tools::Tools {
        services,
        permits: Arc::new(tokio::sync::Semaphore::new(4)),
        work: Arc::new(Mutex::new(tokio::task::JoinSet::new())),
    };
    http::serve(listener, tools, key, stop).await
}
