use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    process::Stdio,
    time::{Duration, Instant},
};
use sumi_application::application::{
    AppServices,
    control::{Access, Command, Reply, public_error},
};
use sumi_vcp::{Grants, HostMessage, NODE_ARG, NodeMessage, Phase, Setup, read_frame, write_frame};
use tokio::{
    io::{AsyncWrite, BufReader},
    sync::watch,
    task::JoinSet,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const IO_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_IN_FLIGHT: usize = 4;

pub(super) async fn run(
    services: AppServices,
    setup: Setup,
    cancel: CancellationToken,
    status: &watch::Sender<Phase>,
) -> Result<()> {
    let mut command = tokio::process::Command::new(std::env::current_exe()?);
    command
        .arg(NODE_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_clear()
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().context("Could not start Sumi VCP node")?;
    let mut work = JoinSet::new();
    let result = async {
        let mut input = child.stdin.take().context("Missing VCP node input")?;
        let mut output = BufReader::new(child.stdout.take().context("Missing VCP node output")?);
        let grants = setup.grants;
        send(&mut input, HostMessage::Start { setup }).await?;
        let mut buffer = Vec::new();
        let mut last_call = 0;
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Ok(()),
                completed = work.join_next(), if !work.is_empty() => {
                    let (call, result) = completed.context("Missing VCP work result")??;
                    send(&mut input, HostMessage::Finished { call, result }).await?;
                }
                frame = read_frame(&mut output, &mut buffer) => match frame? {
                    Some(NodeMessage::Phase { phase }) => { status.send_replace(phase); }
                    Some(NodeMessage::Invoke { call, arguments }) if call > last_call => {
                        last_call = call;
                        if work.len() >= MAX_IN_FLIGHT {
                            send(&mut input, HostMessage::Finished {
                                call, result: Err("Sumi is busy".into())
                            }).await?;
                        } else {
                            let services = services.clone();
                            work.spawn(async move { (call, invoke(&services, grants, arguments).await) });
                        }
                    }
                    Some(NodeMessage::Invoke { .. }) => anyhow::bail!("Repeated VCP node call"),
                    None => anyhow::bail!("VCP node exited"),
                }
            }
        }
    }.await;
    // Pipe closure is the graceful stop signal. Reap the owned child even after a pipe error.
    let child_result = if let Ok(result) = timeout(Duration::from_secs(2), child.wait()).await {
        result.map(|_| ())
    } else {
        child.kill().await
    };
    while let Some(result) = work.join_next().await {
        if result.is_err() {
            log::error!("Sumi VCP command did not complete");
        }
    }
    child_result?;
    result
}

async fn send(input: &mut (impl AsyncWrite + Unpin), message: HostMessage) -> Result<()> {
    timeout(IO_TIMEOUT, write_frame(input, &message)).await?
}

fn parse_command(mut arguments: Value) -> Result<Command, String> {
    let arguments = arguments.as_object_mut().ok_or("Invalid tool arguments")?;
    // Toolbox can pass through an Agent signature. The local grant is the authority.
    arguments.remove("maid");
    arguments.remove("valet");
    for field in ["limit", "offset"] {
        if let Some(value @ Value::String(_)) = arguments.get_mut(field) {
            *value = json!(
                value
                    .as_str()
                    .unwrap()
                    .parse::<u64>()
                    .map_err(|_| "Invalid tool arguments")?
            );
        }
    }
    if let Some(value @ Value::String(_)) = arguments.get_mut("positionMs") {
        let position = value
            .as_str()
            .unwrap()
            .parse::<f64>()
            .map_err(|_| "Invalid tool arguments")?;
        if !position.is_finite() || position < 0. {
            return Err("Invalid tool arguments".into());
        }
        *value = json!(position);
    }
    serde_json::from_value(Value::Object(std::mem::take(arguments)))
        .map_err(|_| "Invalid tool arguments".into())
}

async fn invoke(services: &AppServices, grants: Grants, arguments: Value) -> Result<Value, String> {
    let command = parse_command(arguments)?;
    let access = command.access();
    let allowed = match access {
        Access::Read => true,
        Access::Control => grants.control,
        Access::Replace => grants.replace,
    };
    if !allowed {
        return Err("This operation is disabled in Sumi's VCP settings".into());
    }
    let started = Instant::now();
    let result = command.execute(services).await;
    if access != Access::Read {
        log::info!(
            "VCP playback command outcome={} elapsed_ms={}",
            if result.is_ok() {
                "completed"
            } else {
                "failed"
            },
            started.elapsed().as_millis()
        );
    }
    let result = result.map_err(|error| public_error(&error).to_owned())?;
    match result {
        Reply::Search { tracks } => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "camelCase")]
            struct SearchTrack {
                track_id: String,
                title: Option<String>,
                artist: Option<String>,
                album: Option<String>,
                duration_ms: Option<f64>,
            }

            let tracks: Vec<_> = tracks
                .into_iter()
                .map(|track| SearchTrack {
                    track_id: track.id,
                    title: track.title,
                    artist: track.artist,
                    album: track.album,
                    duration_ms: track.duration_secs.map(|seconds| seconds * 1000.),
                })
                .collect();
            Ok(json!({ "tracks": tracks }))
        }
        reply => serde_json::to_value(reply).map_err(|error| error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_application::application::{AppOptions, AppRuntime};

    #[test]
    fn grants_gate_replacement_independently_and_keep_search_readable() -> anyhow::Result<()> {
        let directory =
            std::env::temp_dir().join(format!("sumi-vcp-host-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory))?;
        let music = directory.join("music");
        std::fs::create_dir_all(&music)?;
        crate::integration::write_wave(&music.join("fixture.wav"), 40)?;
        services
            .analysis()
            .scan_library(
                sumi_application::application::analysis::LibraryScanRequest {
                    path: music.display().to_string(),
                    display_name: None,
                    source_key: None,
                    mode: Default::default(),
                },
            )?
            .blocking_result()?;
        crate::integration::eventually(
            || {
                Ok(!services
                    .library()
                    .search_control_tracks("fixture".into(), 1)?
                    .blocking_result()?
                    .is_empty())
            },
            "publish the scanned VCP fixture",
        )?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let result = invoke(
                &services,
                Grants::default(),
                json!({
                    "command":"searchSongs", "query":"fixture", "limit":"10", "maid":"Fixture"
                }),
            )
            .await
            .unwrap();
            let tracks = result["tracks"].as_array().unwrap();
            assert_eq!(tracks.len(), 1);
            assert!(
                tracks[0]["trackId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
            );
            assert_eq!(tracks[0]["durationMs"], 40000.0);
            assert!(tracks[0].get("id").is_none());
            assert!(tracks[0].get("duration_secs").is_none());
            assert!(
                invoke(&services, Grants::default(), json!({"command":"pause"}))
                    .await
                    .unwrap_err()
                    .contains("disabled")
            );
            let control = Grants {
                control: true,
                replace: false,
            };
            assert!(
                invoke(
                    &services,
                    control,
                    json!({"command":"replaceQueueAndPlay","trackId":"fixture"})
                )
                .await
                .unwrap_err()
                .contains("disabled")
            );
            let replace = Grants {
                control: false,
                replace: true,
            };
            assert!(
                invoke(
                    &services,
                    replace,
                    json!({"command":"addToQueue","trackId":"fixture"})
                )
                .await
                .unwrap_err()
                .contains("disabled")
            );
            assert!(
                invoke(
                    &services,
                    replace,
                    json!({"command":"replaceQueueAndPlay","trackId":"fixture"})
                )
                .await
                .unwrap_err()
                .contains("not found")
            );
            assert!(parse_command(json!({"command":"seek","positionMs":"NaN"})).is_err());
            assert!(parse_command(json!({"command":"pause","trackId":"extra"})).is_err());
        });
        owner.shutdown()?;
        std::fs::remove_dir_all(directory)?;
        Ok(())
    }
}
