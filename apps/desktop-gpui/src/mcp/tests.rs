use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    net::TcpStream,
    time::{Duration, Instant},
};
use sumi_application::application::{AppOptions, AppRuntime};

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
    fn call_data(&self, name: &str, arguments: Value) -> Value {
        let result = self.call(name, arguments);
        assert_ne!(result["isError"], true, "{name}: {result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }
    fn read_resource(&self, uri: &str) -> Value {
        let reply = self.rpc("resources/read", json!({"uri": uri}));
        let contents = &reply["result"]["contents"][0];
        assert_eq!(contents["uri"], uri, "{reply}");
        contents.clone()
    }
    fn read_resource_json(&self, uri: &str) -> Value {
        let contents = self.read_resource(uri);
        assert_eq!(contents["mimeType"], "application/json");
        serde_json::from_str(contents["text"].as_str().unwrap()).unwrap()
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
    assert!(init["result"]["capabilities"]["resources"].is_object());
    let tools = fixture.rpc("tools/list", json!({}));
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert!(!tools.iter().any(|tool| tool["name"] == "get_now_playing"));
    assert!(fixture.rpc("tools/call", json!({"name":"get_now_playing"}))["error"].is_object());
    let play_track = tools
        .iter()
        .find(|tool| tool["name"] == "play_track")
        .unwrap();
    assert_eq!(play_track["annotations"]["destructiveHint"], true);
    assert!(
        play_track["description"]
            .as_str()
            .unwrap()
            .contains("replacing the entire current queue")
    );
    let state = fixture.call("get_playback_status", json!({}));
    assert_ne!(state["isError"], true);
    assert!(!state.to_string().contains("file_path"));
    let resources = fixture.rpc("resources/list", json!({}));
    let resources = resources["result"]["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 6);
    assert_eq!(
        fixture.read_resource_json("sumi://player/status"),
        fixture.call_data("get_playback_status", json!({}))
    );
    assert_eq!(
        fixture.read_resource_json("sumi://player/queue")["total"],
        0
    );
    assert_eq!(
        fixture.read_resource_json("sumi://player/lyrics")["lines"],
        json!([])
    );
    assert_eq!(
        fixture.read_resource_json("sumi://player/artwork")["available"],
        false
    );
    assert_eq!(
        fixture.read_resource_json("sumi://library/overview")["trackCount"],
        0
    );
    assert_eq!(
        fixture.read_resource_json("sumi://library/playlists")["playlists"],
        json!([])
    );
    let playlist = fixture
        .mcp
        .services
        .library()
        .create_playlist("MCP fixture playlist".into(), None)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(
        fixture.read_resource_json("sumi://library/playlists"),
        json!({
            "playlists": [{"id": playlist.playlist_id, "name": playlist.name, "trackCount": 0}],
            "truncated": false
        })
    );
    assert_eq!(
        fixture.rpc(
            "resources/read",
            json!({"uri":"sumi://player/queue?offset=1"})
        )["error"]["code"],
        -32002
    );
    assert_eq!(
        fixture.call("get_queue", json!({"limit": 51}))["isError"],
        true
    );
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
fn fixture_search_play_pause_seek_and_release() -> anyhow::Result<()> {
    let fixture = Fixture::new();
    let music = fixture.directory.join("music");
    fs::create_dir_all(&music).unwrap();
    // Untagged files shorter than 30 seconds are intentionally filtered by the scanner.
    crate::integration::write_wave(&music.join("mcp-fixture.wav"), 40)?;
    crate::integration::write_wave(&music.join("mcp-append.wav"), 40)?;
    crate::integration::write_wave(&music.join("mcp-next.wav"), 40)?;
    fs::write(music.join("mcp-fixture.lrc"), "[00:01.00]MCP test lyrics")?;
    let art_path = music.join("mcp-fixture.png");
    image::RgbImage::from_pixel(2, 2, image::Rgb([30, 60, 90])).save(&art_path)?;
    fixture
        .mcp
        .services
        .analysis()
        .scan_library(
            sumi_application::application::analysis::LibraryScanRequest {
                path: music.display().to_string(),
                display_name: None,
                source_key: None,
                mode: Default::default(),
            },
        )
        .unwrap()
        .blocking_result()
        .unwrap();
    crate::integration::eventually(
        || -> anyhow::Result<bool> {
            Ok(fixture
                .mcp
                .services
                .library()
                .catalog()?
                .blocking_result()?
                .tracks
                .len()
                == 3)
        },
        "scan fixture",
    )?;
    // WAV without tags uses the scanner's filename fallback title.
    let found = fixture.call("search_library", json!({"query":"mcp-fixture"}));
    let data: Value = serde_json::from_str(found["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(data["tracks"][0]["duration_secs"], 40.0);
    let id = data["tracks"][0]["id"]
        .as_str()
        .expect("bounded local search result");
    assert!(id.starts_with("local:"));
    assert!(!data.to_string().contains("music"));
    let append = fixture.call_data("search_library", json!({"query":"mcp-append"}));
    let append_id = &append["tracks"][0]["id"];
    let next = fixture.call_data("search_library", json!({"query":"mcp-next"}));
    let next_id = &next["tracks"][0]["id"];
    let details = fixture.call_data("get_track_details", json!({"id":id}));
    assert_eq!(details["id"], id);
    assert_eq!(details["title"], "mcp-fixture");
    assert_eq!(details["durationMs"], 40000.0);
    assert!(details.get("sourcePath").is_none());
    assert_eq!(
        fixture.read_resource_json("sumi://library/overview")["trackCount"],
        3
    );
    fixture.call_data("add_to_queue", json!({"id":append_id}));
    fixture.call_data("play_next", json!({"id":next_id}));
    assert_eq!(fixture.call_data("get_queue", json!({}))["total"], 2);
    let played = fixture.call_data("play_track", json!({"id":id}));
    assert_eq!(played["queueReplaced"], true);
    assert_eq!(played["queuedCount"], 1);
    crate::integration::eventually(
        || -> anyhow::Result<bool> {
            let state = fixture
                .mcp
                .services
                .playback()
                .snapshot()?
                .blocking_result()?;
            Ok(state.is_playing && !state.is_loading && state.current_time >= 0.2)
        },
        "MCP requested playback",
    )?;
    fixture.call_data("add_to_queue", json!({"id":append_id}));
    fixture.call_data("play_next", json!({"id":next_id}));
    let page = fixture.call_data("get_queue", json!({"limit": 2}));
    assert_eq!(page["total"], 3);
    assert_eq!(page["entries"][0]["entryId"], page["currentEntryId"]);
    assert_eq!(page["entries"][0]["trackId"], id);
    assert_eq!(page["entries"][1]["trackId"], *next_id);
    let rest = fixture.call_data("get_queue", json!({"offset": page["nextOffset"]}));
    assert_eq!(rest["entries"][0]["trackId"], *append_id);
    assert!(rest["nextOffset"].is_null());
    assert_eq!(
        fixture.read_resource_json("sumi://player/queue")["total"],
        3
    );
    let state = fixture.call_data("get_playback_status", json!({}));
    assert_eq!(state["title"], "mcp-fixture");
    assert_eq!(state["isPlaying"], true);
    let lyrics = fixture.read_resource_json("sumi://player/lyrics");
    assert_eq!(lyrics["lines"][0]["text"], "MCP test lyrics");
    assert_eq!(lyrics["lines"][0]["positionMs"], 1000.0);
    let artwork = fixture.read_resource("sumi://player/artwork");
    assert_eq!(artwork["mimeType"], "image/png");
    use base64::Engine;
    let bytes =
        base64::engine::general_purpose::STANDARD.decode(artwork["blob"].as_str().unwrap())?;
    assert_eq!(bytes, fs::read(art_path)?);
    assert_ne!(fixture.call("pause", json!({}))["isError"], true);
    assert_ne!(
        fixture.call("seek", json!({"positionMs":3000}))["isError"],
        true
    );
    crate::integration::eventually(
        || -> anyhow::Result<bool> {
            Ok(fixture
                .mcp
                .services
                .playback()
                .snapshot()?
                .blocking_result()?
                .current_time
                >= 2.9)
        },
        "seek receipt",
    )?;
    assert_ne!(fixture.call("stop", json!({}))["isError"], true);
    fixture.mcp.change(Change::Enabled(false)).unwrap();
    let _listener = TcpListener::bind((Ipv4Addr::LOCALHOST, fixture.port)).unwrap();
    Ok(())
}
