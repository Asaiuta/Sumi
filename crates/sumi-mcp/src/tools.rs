//! MCP is only a typed-service adapter. It never receives paths or arbitrary URLs.
use crate::resources::SumiResource;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::tool::schema_for_input,
    model::*,
    schemars::{self, JsonSchema},
    service::RequestContext,
};
use serde::Deserialize;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::{
    any::Any,
    future::Future,
    sync::{Arc, LazyLock, Mutex},
    time::Instant,
};
use sumi_application::application::{
    AppError, AppServices,
    control::{Command, public_error},
};

#[derive(Clone)]
pub(super) struct Tools {
    pub services: AppServices,
    pub permits: Arc<tokio::sync::Semaphore>,
    pub work: Arc<Mutex<tokio::task::JoinSet<()>>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct QueuePage {
    /// Absolute zero-based offset. Omit to start at the current queue item.
    offset: Option<u64>,
    #[serde(default = "default_queue_limit")]
    #[schemars(range(min = 1, max = 50))]
    limit: u32,
}
fn default_queue_limit() -> u32 {
    20
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Search {
    #[schemars(length(min = 1, max = 200))]
    query: String,
    #[serde(default = "default_limit")]
    #[schemars(range(min = 1, max = 100))]
    limit: usize,
}
fn default_limit() -> usize {
    20
}
impl Search {
    fn validate(&self) -> Result<(), AppError> {
        let query_length = self.query.chars().count();
        if !(1..=200).contains(&query_length) || !(1..=100).contains(&self.limit) {
            return Err(AppError::InvalidInput("Invalid tool arguments".into()));
        }
        Ok(())
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Track {
    #[schemars(length(min = 1, max = 128))]
    id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Seek {
    #[serde(rename = "positionMs")]
    #[schemars(range(min = 0.0))]
    position_ms: f64,
}
fn parameters<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, AppError> {
    serde_json::from_value(value)
        .map_err(|_| AppError::InvalidInput("Invalid tool arguments".into()))
}
fn empty_parameters(value: Value) -> Result<(), AppError> {
    parameters::<Empty>(value).map(|_| ())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolAction {
    PlaybackSnapshot,
    GetQueue,
    Play,
    Pause,
    Stop,
    NextTrack,
    PreviousTrack,
    Seek,
    SearchLibrary,
    TrackDetails,
    PlayTrack,
    AddToQueue,
    PlayNext,
}

struct ToolSpec {
    name: &'static str,
    action: ToolAction,
    description: &'static str,
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    input_schema: Arc<JsonObject>,
}

impl ToolSpec {
    fn definition(&self) -> Tool {
        Tool::new(self.name, self.description, Arc::clone(&self.input_schema)).with_annotations(
            ToolAnnotations::new()
                .read_only(self.read_only)
                .destructive(self.destructive)
                .idempotent(self.idempotent)
                .open_world(false),
        )
    }
}

fn input_schema<T: JsonSchema + Any>() -> Arc<JsonObject> {
    schema_for_input::<T>().expect("MCP tool parameters must be JSON objects")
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
            input_schema: input_schema::<Empty>(),
        },
        ToolSpec {
            name: "get_queue",
            action: ToolAction::GetQueue,
            description: "Read a page of the current queue in playback order. Omit offset to start at the current item. Pass the returned nextOffset to continue.",
            read_only: true,
            destructive: false,
            idempotent: true,
            input_schema: input_schema::<QueuePage>(),
        },
        ToolSpec {
            name: "play",
            action: ToolAction::Play,
            description: "Resume playback; result describes accepted engine state.",
            read_only: false,
            destructive: false,
            idempotent: true,
            input_schema: input_schema::<Empty>(),
        },
        ToolSpec {
            name: "pause",
            action: ToolAction::Pause,
            description: "Pause playback.",
            read_only: false,
            destructive: false,
            idempotent: true,
            input_schema: input_schema::<Empty>(),
        },
        ToolSpec {
            name: "stop",
            action: ToolAction::Stop,
            description: "Stop playback.",
            read_only: false,
            destructive: false,
            idempotent: true,
            input_schema: input_schema::<Empty>(),
        },
        ToolSpec {
            name: "next_track",
            action: ToolAction::NextTrack,
            description: "Play the next queue item.",
            read_only: false,
            destructive: false,
            idempotent: false,
            input_schema: input_schema::<Empty>(),
        },
        ToolSpec {
            name: "previous_track",
            action: ToolAction::PreviousTrack,
            description: "Play the previous queue item.",
            read_only: false,
            destructive: false,
            idempotent: false,
            input_schema: input_schema::<Empty>(),
        },
        ToolSpec {
            name: "seek",
            action: ToolAction::Seek,
            description: "Seek to a nonnegative millisecond position.",
            read_only: false,
            destructive: false,
            idempotent: true,
            input_schema: input_schema::<Seek>(),
        },
        ToolSpec {
            name: "search_library",
            action: ToolAction::SearchLibrary,
            description: "Search local catalog titles, artists and albums. Literal substring, bounded results.",
            read_only: true,
            destructive: false,
            idempotent: true,
            input_schema: input_schema::<Search>(),
        },
        ToolSpec {
            name: "get_track_details",
            action: ToolAction::TrackDetails,
            description: "Read a local catalog track's tags, duration, audio format, file size and artwork availability. Pass a track ID from search_library or get_queue.",
            read_only: true,
            destructive: false,
            idempotent: true,
            input_schema: input_schema::<Track>(),
        },
        ToolSpec {
            name: "play_track",
            action: ToolAction::PlayTrack,
            description: "Immediately play a local track by replacing the entire current queue, including upcoming tracks, with this one track. Use only when the user wants to replace the queue. For appending use add_to_queue. For scheduling the next track use play_next. Pass an ID from search_library. isLoading indicates pending decoding.",
            read_only: false,
            destructive: true,
            idempotent: false,
            input_schema: input_schema::<Track>(),
        },
        ToolSpec {
            name: "add_to_queue",
            action: ToolAction::AddToQueue,
            description: "Append a local track to the end of the current queue while preserving playback and existing entries. Pass an ID from search_library.",
            read_only: false,
            destructive: false,
            idempotent: false,
            input_schema: input_schema::<Track>(),
        },
        ToolSpec {
            name: "play_next",
            action: ToolAction::PlayNext,
            description: "Schedule a local track immediately after the current item, or at the front of the queue if there is no current item. An existing entry for the track moves there when possible. If the only matching entry is the current item, the queue stays as it is. Pass an ID from search_library or get_queue.",
            read_only: false,
            destructive: false,
            idempotent: false,
            input_schema: input_schema::<Track>(),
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
    pub(super) async fn playback_status(&self) -> Result<Value, AppError> {
        self.execute_command(Command::GetPlaybackStatus {}).await
    }

    pub(super) async fn queue_page(
        &self,
        offset: Option<u64>,
        limit: u32,
    ) -> Result<Value, AppError> {
        self.execute_command(Command::GetQueue { offset, limit })
            .await
    }

    async fn execute_command(&self, command: Command) -> Result<Value, AppError> {
        serde_json::to_value(command.execute(&self.services).await?)
            .map_err(|error| AppError::Failed(error.to_string()))
    }

    async fn run_owned<T: Send + 'static>(
        &self,
        operation: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, ErrorData> {
        let permit = self
            .permits
            .clone()
            .try_acquire_owned()
            .map_err(|_| ErrorData::internal_error("MCP is busy", None))?;
        let (sender, receiver) = tokio::sync::oneshot::channel();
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
                if sender.send(operation.await).is_err() {
                    log::debug!("MCP client disconnected before the response was delivered");
                }
            });
        }
        receiver
            .await
            .map_err(|_| ErrorData::internal_error("MCP worker failed", None))
    }

    async fn execute(&self, action: ToolAction, arguments: Value) -> Result<Value, AppError> {
        let command = match action {
            ToolAction::SearchLibrary => {
                let input: Search = parameters(arguments)?;
                input.validate()?;
                Command::SearchSongs {
                    query: input.query,
                    limit: input.limit as u32,
                }
            }
            ToolAction::TrackDetails
            | ToolAction::PlayTrack
            | ToolAction::AddToQueue
            | ToolAction::PlayNext => {
                let Track { id: track_id } = parameters(arguments)?;
                match action {
                    ToolAction::TrackDetails => Command::GetTrackDetails { track_id },
                    ToolAction::PlayTrack => Command::ReplaceQueueAndPlay { track_id },
                    ToolAction::AddToQueue => Command::AddToQueue { track_id },
                    _ => Command::PlayNext { track_id },
                }
            }
            ToolAction::Seek => {
                let Seek { position_ms } = parameters(arguments)?;
                Command::Seek { position_ms }
            }
            ToolAction::GetQueue => {
                let QueuePage { offset, limit } = parameters(arguments)?;
                Command::GetQueue { offset, limit }
            }
            _ => {
                empty_parameters(arguments)?;
                match action {
                    ToolAction::PlaybackSnapshot => Command::GetPlaybackStatus {},
                    ToolAction::Play => Command::Resume {},
                    ToolAction::Pause => Command::Pause {},
                    ToolAction::Stop => Command::Stop {},
                    ToolAction::NextTrack => Command::NextTrack {},
                    ToolAction::PreviousTrack => Command::PreviousTrack {},
                    _ => unreachable!(),
                }
            }
        };
        self.execute_command(command).await
    }
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder().enable_tools().enable_resources().build(),
        )
            .with_server_info(Implementation::new("sumi", env!("CARGO_PKG_VERSION")))
            .with_instructions("Read playback and library context with resources/list and resources/read. play_track replaces the full queue. Use add_to_queue to append and play_next to schedule a track after the current item.")
    }
    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(SumiResource::list()))
    }
    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let resource = SumiResource::from_uri(&request.uri)
            .ok_or_else(|| ErrorData::resource_not_found("Unknown resource", None))?;
        let app = self.clone();
        let contents = self
            .run_owned(async move { resource.read(&app).await })
            .await?
            .map_err(|error| ErrorData::internal_error(public_error(&error), None))?;
        Ok(ReadResourceResult::new(vec![contents]).into())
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
        let started = Instant::now();
        let app = self.clone();
        let request_id: String = context
            .id
            .to_string()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        let result = self
            .run_owned(async move {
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
                result
            })
            .await?;
        let response = match result {
            Ok(value) => CallToolResult::success(vec![ContentBlock::text(value.to_string())]),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(public_error(&error))]),
        };
        Ok(response.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_schemas_come_from_the_runtime_parameter_types() {
        let definitions = definitions();
        let search = definitions
            .iter()
            .find(|tool| tool.name == "search_library")
            .unwrap();
        let search_schema = &search.input_schema;
        assert_eq!(search_schema["additionalProperties"], false);
        assert_eq!(search_schema["required"], json!(["query"]));
        assert_eq!(search_schema["properties"]["query"]["minLength"], 1);
        assert_eq!(search_schema["properties"]["query"]["maxLength"], 200);
        assert_eq!(search_schema["properties"]["limit"]["minimum"], 1);
        assert_eq!(search_schema["properties"]["limit"]["maximum"], 100);
        assert_eq!(search_schema["properties"]["limit"]["default"], 20);

        let track = definitions
            .iter()
            .find(|tool| tool.name == "play_track")
            .unwrap();
        assert_eq!(track.input_schema["additionalProperties"], false);
        assert_eq!(track.input_schema["required"], json!(["id"]));
        assert_eq!(track.input_schema["properties"]["id"]["minLength"], 1);
        assert_eq!(track.input_schema["properties"]["id"]["maxLength"], 128);

        let seek = definitions.iter().find(|tool| tool.name == "seek").unwrap();
        assert_eq!(seek.input_schema["required"], json!(["positionMs"]));
        assert_eq!(
            seek.input_schema["properties"]["positionMs"]["minimum"],
            json!(0.0)
        );
    }

    #[test]
    fn parameter_types_reject_values_outside_the_published_schema() {
        assert!(parameters::<Empty>(json!({ "extra": true })).is_err());
        assert!(
            Search {
                query: "".into(),
                limit: 20,
            }
            .validate()
            .is_err()
        );
        assert!(
            Search {
                query: "valid".into(),
                limit: 101,
            }
            .validate()
            .is_err()
        );
    }
}
