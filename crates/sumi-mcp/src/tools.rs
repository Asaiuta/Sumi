//! MCP is only a typed-service adapter. It never receives paths or arbitrary URLs.
use rmcp::{model::*, service::RequestContext, ErrorData, RoleServer, ServerHandler};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    sync::{Arc, LazyLock, Mutex},
    time::Instant,
};
use sumi_app::application::{playback::PlaybackSnapshot, AppError, AppServices};

#[derive(Clone)]
pub(super) struct Tools {
    pub services: AppServices,
    pub permits: Arc<tokio::sync::Semaphore>,
    pub work: Arc<Mutex<tokio::task::JoinSet<()>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    #[serde(default = "default_limit")]
    limit: usize,
}
fn default_limit() -> usize {
    20
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seek {
    #[serde(rename = "positionMs")]
    position_ms: f64,
}

fn parameters<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, AppError> {
    serde_json::from_value(value)
        .map_err(|_| AppError::InvalidInput("Invalid tool arguments".into()))
}
fn bounded(value: Option<String>) -> Option<String> {
    value.map(|v| v.chars().take(256).collect())
}
fn snapshot(value: PlaybackSnapshot) -> Value {
    json!({"isPlaying":value.is_playing, "isPaused":value.is_paused,
        "isLoading":value.is_loading, "positionMs":value.current_time * 1000.,
        "durationMs":value.duration * 1000., "volume":value.volume,
        "title":bounded(value.title),
        "artist":bounded(value.artist), "album":bounded(value.album),
        "repeat":value.repeat_mode, "shuffle":value.shuffle_mode})
}

pub(super) fn definitions() -> &'static [Tool] {
    static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
        [
        ("get_playback_status", "Read playback state; all times are milliseconds.", true, json!({}), vec![]),
        ("get_now_playing", "Read current track without local paths or lyrics.", true, json!({}), vec![]),
        ("play", "Resume playback; result describes accepted engine state.", false, json!({}), vec![]),
        ("pause", "Pause playback.", false, json!({}), vec![]),
        ("stop", "Stop playback.", false, json!({}), vec![]),
        ("next_track", "Play the next queue item.", false, json!({}), vec![]),
        ("previous_track", "Play the previous queue item.", false, json!({}), vec![]),
        ("seek", "Seek to a nonnegative millisecond position.", false,
            json!({"positionMs":{"type":"number","minimum":0}}), vec!["positionMs"]),
        ("search_library", "Search local catalog titles, artists and albums. Literal substring, bounded results.", true,
            json!({"query":{"type":"string","minLength":1,"maxLength":200},"limit":{"type":"integer","minimum":1,"maximum":100,"default":20}}), vec!["query"]),
        ("play_track", "Replace the queue with a local catalog ID returned by search_library and request playback. isLoading indicates pending decoding.", false,
            json!({"id":{"type":"string","minLength":1,"maxLength":128}}), vec!["id"]),
    ].into_iter().map(|(name, description, read, properties, required)| {
        let mut schema = JsonObject::new();
        schema.insert("type".into(), json!("object"));
        schema.insert("properties".into(), properties);
        schema.insert("required".into(), json!(required));
        schema.insert("additionalProperties".into(), json!(false));
        Tool::new(name, description, schema).with_annotations(
            ToolAnnotations::new().read_only(read).destructive(name == "play_track")
                .idempotent(read || matches!(name, "play" | "pause" | "stop" | "seek"))
                .open_world(false))
    }).collect()
    });
    &TOOLS
}

impl Tools {
    async fn execute(&self, name: &str, arguments: Value) -> Result<Value, AppError> {
        let playback = self.services.playback();
        match name {
            "search_library" => {
                let Search { query, limit } = parameters(arguments)?;
                let tracks = self
                    .services
                    .library()
                    .search_control_tracks(query, limit)?
                    .result()
                    .await?;
                Ok(json!({"tracks":tracks}))
            }
            "play_track" => {
                let Track { id } = parameters(arguments)?;
                let id = self
                    .services
                    .library()
                    .resolve_control_track(id)?
                    .result()
                    .await?;
                Ok(snapshot(
                    self.services
                        .queue()
                        .replace_from_media(vec![id], None)?
                        .result()
                        .await?
                        .state,
                ))
            }
            "seek" => {
                let Seek { position_ms } = parameters(arguments)?;
                if !position_ms.is_finite() || position_ms < 0. {
                    return Err(AppError::InvalidInput("Invalid position".into()));
                }
                Ok(snapshot(
                    playback.seek(position_ms / 1000.)?.result().await?,
                ))
            }
            _ => {
                let _: Empty = parameters(arguments)?;
                let result = match name {
                    "get_playback_status" | "get_now_playing" => {
                        playback.snapshot()?.result().await?
                    }
                    "play" => playback.play()?.result().await?,
                    "pause" => playback.pause()?.result().await?,
                    "stop" => playback.stop()?.result().await?,
                    "next_track" => self.services.queue().next()?.result().await?.snapshot,
                    "previous_track" => self.services.queue().previous()?.result().await?,
                    _ => return Err(AppError::InvalidInput("Unknown tool".into())),
                };
                Ok(snapshot(result))
            }
        }
    }
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("sumi", env!("CARGO_PKG_VERSION")))
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(definitions().to_vec()))
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let definition = definitions()
            .iter()
            .find(|tool| tool.name == request.name)
            .ok_or_else(|| ErrorData::invalid_params("Unknown tool", None))?;
        let permit = self
            .permits
            .clone()
            .try_acquire_owned()
            .map_err(|_| ErrorData::internal_error("MCP is busy", None))?;
        let started = Instant::now();
        let app = self.clone();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let request_id: String = context
            .id
            .to_string()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        {
            let mut work = self
                .work
                .lock()
                .map_err(|_| ErrorData::internal_error("MCP work unavailable", None))?;
            while work.try_join_next().is_some() {}
            // Disconnect/deadline drops only the reply. The runtime retains this
            // accepted operation and its permit through terminal completion.
            work.spawn(async move {
                let _permit = permit;
                let result = app
                    .execute(
                        &request.name,
                        Value::Object(request.arguments.unwrap_or_default()),
                    )
                    .await;
                if !definition
                    .annotations
                    .as_ref()
                    .is_some_and(|a| a.read_only_hint == Some(true))
                {
                    log::info!(
                        "MCP write tool={} request={} outcome={} elapsed_ms={}",
                        definition.name,
                        request_id,
                        if result.is_ok() {
                            "completed"
                        } else {
                            "failed"
                        },
                        started.elapsed().as_millis()
                    );
                }
                if sender.send(result).is_err() {
                    log::debug!("MCP client disconnected before the tool response was delivered");
                }
            });
        }
        let result = receiver
            .await
            .map_err(|_| ErrorData::internal_error("MCP worker failed", None))?;
        let response = match result {
            Ok(value) => CallToolResult::success(vec![ContentBlock::text(value.to_string())]),
            Err(error) => {
                let message = match error {
                    AppError::Busy => "Application is busy; retry later",
                    AppError::Closing | AppError::Cancelled => "Application is closing",
                    AppError::NotFound(_) => "Catalog or queue item was not found",
                    AppError::InvalidInput(_) => "Invalid tool arguments",
                    _ => "Application operation failed; inspect local diagnostics",
                };
                CallToolResult::error(vec![ContentBlock::text(message)])
            }
        };
        Ok(response.into())
    }
}
