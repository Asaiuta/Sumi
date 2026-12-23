use crate::tools::Tools;
use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::model::{Resource, ResourceContents};
use serde_json::{Value, json};
use sumi_application::application::{AppError, control::bounded};

#[derive(Clone, Copy)]
pub(super) enum SumiResource {
    Status,
    Queue,
    Lyrics,
    Artwork,
    LibraryOverview,
    Playlists,
}

impl SumiResource {
    const ALL: [Self; 6] = [
        Self::Status,
        Self::Queue,
        Self::Lyrics,
        Self::Artwork,
        Self::LibraryOverview,
        Self::Playlists,
    ];

    fn uri(self) -> &'static str {
        match self {
            Self::Status => "sumi://player/status",
            Self::Queue => "sumi://player/queue",
            Self::Lyrics => "sumi://player/lyrics",
            Self::Artwork => "sumi://player/artwork",
            Self::LibraryOverview => "sumi://library/overview",
            Self::Playlists => "sumi://library/playlists",
        }
    }

    pub(super) fn list() -> Vec<Resource> {
        Self::ALL
            .into_iter()
            .map(|resource| {
                let (name, description) = match resource {
                    Self::Status => ("Playback status", "Current track and playback state."),
                    Self::Queue => (
                        "Playback queue",
                        "Up to 50 queue entries starting at the current item, in playback order. Use get_queue to browse further.",
                    ),
                    Self::Lyrics => ("Current lyrics", "Local or embedded lyrics for the current track, with line timings in milliseconds."),
                    Self::Artwork => ("Current artwork", "Local or cached cover image for the current track as a binary resource when available and within the response limit."),
                    Self::LibraryOverview => ("Library overview", "Catalog track count and total size of the catalog's physical assets."),
                    Self::Playlists => ("Local playlists", "Up to 50 local playlists with names and track counts."),
                };
                let definition = Resource::new(resource.uri(), name).with_description(description);
                match resource {
                    Self::Artwork => definition,
                    _ => definition.with_mime_type("application/json"),
                }
            })
            .collect()
    }

    pub(super) fn from_uri(uri: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|resource| resource.uri() == uri)
    }

    pub(super) async fn read(self, app: &Tools) -> Result<ResourceContents, AppError> {
        let data: Value = match self {
            Self::Status => app.playback_status().await?,
            Self::Queue => app.queue_page(None, 50).await?,
            Self::Lyrics => lyrics(app).await?,
            Self::Artwork => return self.artwork(app).await,
            Self::LibraryOverview => {
                let stats = app
                    .services
                    .library()
                    .control_library_summary()?
                    .result()
                    .await?;
                json!({"trackCount": stats.total_count, "sizeBytes": stats.total_size_bytes})
            }
            Self::Playlists => {
                let records = app
                    .services
                    .library()
                    .control_playlist_preview()?
                    .result()
                    .await?;
                let truncated = records.len() > 50;
                let playlists: Vec<_> = records
                    .into_iter()
                    .take(50)
                    .map(|record| {
                        json!({
                            "id": record.playlist_id,
                            "name": bounded(Some(record.name)),
                            "trackCount": record.track_count,
                        })
                    })
                    .collect();
                json!({"playlists": playlists, "truncated": truncated})
            }
        };
        Ok(self.json(data))
    }

    fn json(self, data: Value) -> ResourceContents {
        ResourceContents::text(data.to_string(), self.uri()).with_mime_type("application/json")
    }

    async fn artwork(self, app: &Tools) -> Result<ResourceContents, AppError> {
        let state = app.services.playback().snapshot()?.result().await?;
        let Some(id) = state
            .media_id
            .as_ref()
            .filter(|_| !state.track_identity_pending)
        else {
            return Ok(self.json(json!({"available": false})));
        };
        let cover = app.services.assets().cover(id.clone())?.result().await;
        let latest = app.services.playback().snapshot()?.result().await?;
        if latest.track_identity_pending
            || latest.media_id.as_ref() != Some(id)
            || latest.current_queue_entry_id != state.current_queue_entry_id
        {
            return Err(AppError::Conflict(
                "Track changed while reading artwork".into(),
            ));
        }
        let cover = match cover {
            Ok(cover) => cover,
            Err(AppError::NotFound(_)) => {
                return Ok(self.json(json!({"available": false})));
            }
            Err(error) => return Err(error),
        };
        let mime_type = match cover.mime_type.as_str() {
            "image/jpeg" | "image/png" | "image/webp" | "image/gif" => cover.mime_type,
            _ => {
                return Ok(
                    self.json(json!({"available": true, "imageOmitted": "unsupportedFormat"}))
                );
            }
        };
        // Leave room for base64 expansion and the MCP response envelope.
        if cover.bytes.len() > 160 * 1024 {
            return Ok(self.json(
                json!({"available": true, "imageOmitted": "sizeLimit", "mimeType": mime_type}),
            ));
        }
        Ok(
            ResourceContents::blob(STANDARD.encode(&cover.bytes), self.uri())
                .with_mime_type(mime_type),
        )
    }
}

async fn lyrics(app: &Tools) -> Result<Value, AppError> {
    let value = app
        .services
        .assets()
        .current_local_lyrics()?
        .result()
        .await?;
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    for line in value.lyrics.iter() {
        let line = json!({
            "positionMs": line.time * 1000.,
            "endMs": line.end_time.map(|seconds| seconds * 1000.),
            "text": line.text,
            "translation": line.translated,
            "romanization": line.roman,
        });
        bytes += line.to_string().len() + 1;
        if bytes > 64 * 1024 {
            truncated = true;
            break;
        }
        lines.push(line);
    }
    Ok(json!({"lines": lines, "truncated": truncated}))
}
