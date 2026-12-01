//! MCP is only a typed-service adapter. It never receives paths or arbitrary URLs.
use rmcp::{model::*, service::RequestContext, ErrorData, RoleServer, ServerHandler};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    sync::{Arc, LazyLock, Mutex},
    time::Instant,
};
use sumi_application::application::{playback::PlaybackSnapshot, AppError, AppServices};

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
fn empty_parameters(value: Value) -> Result<(), AppError> {
    parameters::<Empty>(value).map(|_| ())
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolAction {
    PlaybackSnapshot,
    Play,
    Pause,
    Stop,
    NextTrack,
    PreviousTrack,
    Seek,
    SearchLibrary,
    PlayTrack,
}

struct ToolSpec {
    name: &'static str,
    action: ToolAction,
    description: &'static str,
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    properties: Value,
    required: &'static [&'static str],
}

impl ToolSpec {
    fn definition(&self) -> Tool {
        let mut schema = JsonObject::new();
        schema.insert("type".into(), json!("object"));
        schema.insert("properties".into(), self.properties.clone());
        schema.insert("required".into(), json!(self.required));
        schema.insert("additionalProperties".into(), json!(false));

        Tool::new(self.name, self.description, schema).with_annotations(
            ToolAnnotations::new()
                .read_only(self.read_only)
                .destructive(self.destructive)
                .idempotent(self.idempotent)
                .open_world(false),
        )
    }
}

static TOOL_SPECS: LazyLock<Vec<ToolSpec>> = LazyLock::new(|| {
    vec![
        ToolSpec {
            name: "get_playback_status",
            action: ToolAction::PlaybackSnapshot,
            description: "Read playback state; all times are milliseconds.",
            read_only: true,
            destructive: false,
            idempotent: true,
            properties: json!({}),
            required: &[],
        },
        ToolSpec {
            name: "get_now_playing",
            action: ToolAction::PlaybackSnapshot,
            description: "Read current track without local paths or lyrics.",
            read_only: true,
            destructive: false,
            idempotent: true,
            properties: json!({}),
            required: &[],
        },
        ToolSpec {
            name: "play",
            action: ToolAction::Play,
            description: "Resume playback; result describes accepted engine state.",
            read_only: false,
            destructive: false,
            idempotent: true,
            properties: json!({}),
            required: &[],
        },
        ToolSpec {
            name: "pause",
            action: ToolAction::Pause,
            description: "Pause playback.",
            read_only: false,
            destructive: false,
            idempotent: true,
            properties: json!({}),
            required: &[],
        },
        ToolSpec {
            name: "stop",
            action: ToolAction::Stop,
            description: "Stop playback.",
            read_only: false,
            destructive: false,
            idempotent: true,
            properties: json!({}),
            required: &[],
        },
        ToolSpec {
            name: "next_track",
            action: ToolAction::NextTrack,
            description: "Play the next queue item.",
            read_only: false,
            destructive: false,
            idempotent: false,
            properties: json!({}),
            required: &[],
        },
        ToolSpec {
            name: "previous_track",
            action: ToolAction::PreviousTrack,
            description: "Play the previous queue item.",
            read_only: false,
            destructive: false,
            idempotent: false,
            properties: json!({}),
            required: &[],
        },
        ToolSpec {
            name: "seek",
            action: ToolAction::Seek,
            description: "Seek to a nonnegative millisecond position.",
            read_only: false,
            destructive: false,
            idempotent: true,
            properties: json!({"positionMs":{"type":"number","minimum":0}}),
            required: &["positionMs"],
        },
        ToolSpec {
            name: "search_library",
            action: ToolAction::SearchLibrary,
            description: "Search local catalog titles, artists and albums. Literal substring, bounded results.",
            read_only: true,
            destructive: false,
            idempotent: true,
            properties: json!({
                "query":{"type":"string","minLength":1,"maxLength":200},
                "limit":{"type":"integer","minimum":1,"maximum":100,"default":20}
            }),
            required: &["query"],
        },
        ToolSpec {
            name: "play_track",
            action: ToolAction::PlayTrack,
            description: "Replace the queue with a local catalog ID returned by search_library and request playback. isLoading indicates pending decoding.",
            read_only: false,
            destructive: true,
            idempotent: false,
            properties: json!({"id":{"type":"string","minLength":1,"maxLength":128}}),
            required: &["id"],
        },
    ]
});

fn tool_specs() -> &'static [ToolSpec] {
    &TOOL_SPECS
}

pub(super) fn definitions() -> Vec<Tool> {
    tool_specs().iter().map(ToolSpec::definition).collect()
}

impl Tools {
    async fn execute(&self, action: ToolAction, arguments: Value) -> Result<Value, AppError> {
        let playback = self.services.playback();
        match action {
            ToolAction::SearchLibrary => {
                let Search { query, limit } = parameters(arguments)?;
                let tracks = self
                    .services
                    .library()
                    .search_control_tracks(query, limit)?
                    .result()
                    .await?;
                Ok(json!({"tracks":tracks}))
            }
            ToolAction::PlayTrack => {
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
            ToolAction::Seek => {
                let Seek { position_ms } = parameters(arguments)?;
                if !position_ms.is_finite() || position_ms < 0. {
                    return Err(AppError::InvalidInput("Invalid position".into()));
                }
                Ok(snapshot(
                    playback.seek(position_ms / 1000.)?.result().await?,
                ))
            }
            ToolAction::PlaybackSnapshot => {
                empty_parameters(arguments)?;
                Ok(snapshot(playback.snapshot()?.result().await?))
            }
            ToolAction::Play => {
                empty_parameters(arguments)?;
                Ok(snapshot(playback.play()?.result().await?))
            }
            ToolAction::Pause => {
                empty_parameters(arguments)?;
                Ok(snapshot(playback.pause()?.result().await?))
            }
            ToolAction::Stop => {
                empty_parameters(arguments)?;
                Ok(snapshot(playback.stop()?.result().await?))
            }
            ToolAction::NextTrack => {
                empty_parameters(arguments)?;
                Ok(snapshot(
                    self.services.queue().next()?.result().await?.snapshot,
                ))
            }
            ToolAction::PreviousTrack => {
                empty_parameters(arguments)?;
                Ok(snapshot(self.services.queue().previous()?.result().await?))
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
        Ok(ListToolsResult::with_all_items(definitions()))
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let spec = tool_specs()
            .iter()
            .find(|spec| spec.name == request.name)
            .ok_or_else(|| ErrorData::invalid_params("Unknown tool", None))?;
        let action = spec.action;
        let tool_name = spec.name;
        let read_only = spec.read_only;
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
                    .execute(action, Value::Object(request.arguments.unwrap_or_default()))
                    .await;
                if !read_only {
                    log::info!(
                        "MCP write tool={} request={} outcome={} elapsed_ms={}",
                        tool_name,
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
