use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    net::TcpStream,
    time::{Duration, Instant},
};
use sumi_app::application::{AppOptions, AppRuntime};

fn port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}
struct Fixture {
    directory: PathBuf,
    runtime: Option<AppRuntime>,
    mcp: Mcp,
    client: reqwest::blocking::Client,
    port: u16,
    key: String,
}
impl Fixture {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("sumi-mcp-test-{}", rand::random::<u64>()));
        let (runtime, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let mcp = Mcp::new(services);
        mcp.open(directory.clone()).unwrap();
        assert!(!mcp.status().enabled);
        assert!(mcp.state.lock().unwrap().running.is_none());
        let port = port();
        mcp.change(Change::Port(port)).unwrap();
        let state = mcp.change(Change::Enabled(true)).unwrap();
        assert!(state.error.is_none(), "{:?}", state.error);
        assert_eq!(state.listening_port, Some(port));
        let config: Value =
            serde_json::from_str(&mcp.client_config().unwrap().copy_text().unwrap()).unwrap();
        let key = config["mcpServers"]["sumi"]["headers"]["X-MCP-Key"]
            .as_str()
            .unwrap()
            .to_owned();
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap();
        Self {
            directory,
            runtime: Some(runtime),
            mcp,
            client,
            port,
            key,
        }
    }
    fn request(&self) -> reqwest::blocking::RequestBuilder {
        self.client
            .post(format!("http://127.0.0.1:{}/mcp", self.port))
            .header("X-MCP-Key", &self.key)
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .header("MCP-Protocol-Version", "2025-11-25")
    }
    fn rpc(&self, method: &str, params: Value) -> Value {
        let response = self
            .request()
            .json(&json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params}))
            .send()
            .unwrap();
        let status = response.status();
        let body = response.text().unwrap();
        assert!(status.is_success(), "{status}: {body}");
        serde_json::from_str(&body).unwrap()
    }
    fn call(&self, name: &str, arguments: Value) -> Value {
        self.rpc("tools/call", json!({"name":name,"arguments":arguments}))["result"].clone()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.mcp.shutdown().unwrap();
        self.runtime.take().unwrap().shutdown().unwrap();
        fs::remove_dir_all(&self.directory).unwrap();
    }
}

#[test]
fn review_regression_shutdown_signal_does_not_wait_for_configuration_lock() {
    let fixture = Fixture::new();
    let state = fixture.mcp.state.lock().unwrap();
    // A restart retains this lock while joining accepted server operations.
    // The UI must still be able to signal application shutdown in that interval.
    std::thread::scope(|scope| {
        let (sent, received) = std::sync::mpsc::channel();
        let mcp = &fixture.mcp;
        let worker = scope.spawn(move || {
            mcp.request_shutdown();
            sent.send(()).unwrap();
        });
        let signalled = received.recv_timeout(Duration::from_secs(1));
        drop(state);
        worker.join().unwrap();
        assert!(
            signalled.is_ok(),
            "shutdown notification waited for MCP state"
        );
    });
    assert!(fixture.mcp.change(Change::Restart).is_err());
}

#[test]
fn protocol_auth_limits_restart_and_shutdown() {
    let fixture = Fixture::new();
    let init = fixture.rpc("initialize", json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}));
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    let tools = fixture.rpc("tools/list", json!({}));
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 10);
    let state = fixture.call("get_playback_status", json!({}));
    assert_ne!(state["isError"], true);
    assert!(!state.to_string().contains("file_path"));
    for key in [None, Some("wrong")] {
        let mut request = fixture
            .client
            .post(format!("http://127.0.0.1:{}/mcp", fixture.port));
        if let Some(key) = key {
            request = request.header("X-MCP-Key", key);
        }
        assert_eq!(request.json(&json!({})).send().unwrap().status(), 401);
    }
    assert_eq!(
        fixture
            .request()
            .header("Mcp-Session-Id", "stale")
            .json(&json!({}))
            .send()
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        fixture
            .request()
            .header("X-MCP-Key", "wrong")
            .json(&json!({}))
            .send()
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        fixture
            .request()
            .header("Origin", "https://hostile.invalid")
            .json(&json!({}))
            .send()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        fixture
            .request()
            .header("Host", "hostile.invalid")
            .json(&json!({}))
            .send()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        fixture
            .request()
            .header("Content-Type", "application/json")
            .body(" ".repeat(65 * 1024))
            .send()
            .unwrap()
            .status(),
        413
    );
    assert_eq!(
        fixture.call("seek", json!({"positionMs":-1}))["isError"],
        true
    );
    assert_eq!(
        fixture.call("play_track", json!({"id":"C:/private/arbitrary.wav"}))["isError"],
        true
    );
    assert_eq!(
        fixture.call("search_library", json!({"query":"x", "limit":101}))["isError"],
        true
    );
    assert_eq!(
        fixture.call("pause", json!({"extra":true}))["isError"],
        true
    );
    // Exhaust the same admission semaphore used by real HTTP tool calls.
    // Accepted operations retain permits even if their HTTP reply disappears.
    let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let tools = super::tools::Tools {
        services: fixture.mcp.services.clone(),
        permits: permits.clone(),
        work: Default::default(),
    };
    let guard = permits.try_acquire_many_owned(4).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let busy_port = listener.local_addr().unwrap().port();
    let stop = CancellationToken::new();
    let cancel = stop.clone();
    let key = fixture.key.clone();
    let worker = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(super::http::serve(listener, tools, key, cancel))
            .unwrap();
    });
    let busy: Value = fixture
        .client
        .post(format!("http://127.0.0.1:{busy_port}/mcp"))
        .header("X-MCP-Key", &fixture.key)
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0", "id":2, "method":"tools/call",
            "params":{"name":"get_playback_status","arguments":{}}}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    stop.cancel();
    worker.join().unwrap();
    assert_eq!(busy["error"]["message"], "MCP is busy");
    drop(guard);
    assert!(
        fixture.rpc("tools/call", json!({"name":"run_command","arguments":{}}))["error"]
            .is_object()
    );
    assert!(
        !fs::read_to_string(fixture.directory.join("mcp-private.json"))
            .unwrap()
            .contains(&fixture.key)
    );
    for _ in 0..3 {
        fixture.mcp.change(Change::Enabled(false)).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, fixture.port)).unwrap();
        assert!(
            TcpStream::connect_timeout(
                &([127, 0, 0, 1], fixture.port).into(),
                Duration::from_millis(200)
            )
            .is_ok()
        );
        let failed = fixture.mcp.change(Change::Enabled(true)).unwrap();
        assert!(failed.error.is_some());
        assert!(failed.listening_port.is_none());
        drop(listener);
        fixture.mcp.change(Change::Restart).unwrap();
        assert_eq!(fixture.mcp.status().listening_port, Some(fixture.port));
    }
    let slow = TcpStream::connect((Ipv4Addr::LOCALHOST, fixture.port)).unwrap();
    let started = Instant::now();
    fixture.mcp.shutdown().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    let _listener = TcpListener::bind((Ipv4Addr::LOCALHOST, fixture.port)).unwrap();
    drop(slow);
    assert!(fixture.mcp.change(Change::Enabled(true)).is_err());
}

#[test]
#[ignore = "real output device; silent local PCM only"]
fn fixture_search_play_pause_seek_and_release() {
    let fixture = Fixture::new();
    let music = fixture.directory.join("music");
    fs::create_dir_all(&music).unwrap();
    // Untagged files shorter than 30 seconds are intentionally filtered by the scanner.
    crate::integration::write_wave(&music.join("mcp-fixture.wav"), 40);
    fixture
        .mcp
        .services
        .analysis()
        .scan_library(sumi_app::application::analysis::LibraryScanRequest {
            path: music.display().to_string(),
            display_name: None,
            source_key: None,
            mode: Default::default(),
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    crate::integration::eventually(
        || {
            fixture
                .mcp
                .services
                .library()
                .catalog()
                .unwrap()
                .blocking_result()
                .unwrap()
                .tracks
                .len()
                == 1
        },
        "scan fixture",
    );
    // WAV without tags uses the scanner's filename fallback title.
    let found = fixture.call("search_library", json!({"query":"mcp-fixture"}));
    let data: Value = serde_json::from_str(found["content"][0]["text"].as_str().unwrap()).unwrap();
    let id = data["tracks"][0]["id"]
        .as_str()
        .expect("bounded local search result");
    assert!(id.starts_with("local:"));
    assert!(!data.to_string().contains("music"));
    assert_ne!(
        fixture.call("play_track", json!({"id":id}))["isError"],
        true
    );
    crate::integration::eventually(
        || {
            let state = fixture
                .mcp
                .services
                .playback()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap();
            state.is_playing && !state.is_loading && state.current_time >= 0.2
        },
        "MCP requested playback",
    );
    assert_ne!(fixture.call("pause", json!({}))["isError"], true);
    assert_ne!(
        fixture.call("seek", json!({"positionMs":3000}))["isError"],
        true
    );
    crate::integration::eventually(
        || {
            fixture
                .mcp
                .services
                .playback()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .current_time
                >= 2.9
        },
        "seek receipt",
    );
    assert_ne!(fixture.call("stop", json!({}))["isError"], true);
    fixture.mcp.change(Change::Enabled(false)).unwrap();
    let _listener = TcpListener::bind((Ipv4Addr::LOCALHOST, fixture.port)).unwrap();
}
