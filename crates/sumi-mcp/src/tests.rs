use super::{http, tools};
use serde_json::{json, Value};
use std::{
    fs,
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use sumi_application::application::{AppOptions, AppRuntime};
use tokio_util::sync::CancellationToken;

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn create() -> Self {
        let path =
            std::env::temp_dir().join(format!("sumi-mcp-admission-{}", rand::random::<u64>()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            log::warn!(
                "Could not remove MCP test directory {}: {error}",
                self.0.display()
            );
        }
    }
}

#[test]
fn exhausted_tool_admission_is_reported_as_busy() {
    let directory = TestDirectory::create();
    let (runtime, services) = AppRuntime::start(AppOptions::in_directory(&directory.0)).unwrap();
    let permits = Arc::new(tokio::sync::Semaphore::new(4));
    let tools = tools::Tools {
        services,
        permits: permits.clone(),
        work: Arc::new(Mutex::new(tokio::task::JoinSet::new())),
    };
    let guard = permits.try_acquire_many_owned(4).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = CancellationToken::new();
    let server_stop = stop.clone();
    let worker = thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(http::serve(listener, tools, "test-key".into(), server_stop))
            .unwrap();
    });
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let busy = client
        .post(format!("http://127.0.0.1:{port}/mcp"))
        .header("X-MCP-Key", "test-key")
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0", "id":2, "method":"tools/call",
            "params":{"name":"get_playback_status","arguments":{}}}))
        .send()
        .and_then(|response| response.json::<Value>());
    stop.cancel();
    worker.join().unwrap();
    let busy = busy.unwrap();
    assert_eq!(busy["error"]["message"], "MCP is busy");
    drop(guard);
    runtime.shutdown().unwrap();
}
