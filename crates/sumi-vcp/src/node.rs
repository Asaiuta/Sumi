use crate::{
    FRAME_LIMIT, Grants, HostMessage, NodeMessage, Phase, Setup, read_frame, validate_endpoint,
    validate_key, validate_names, write_frame,
};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncWrite, BufReader},
    net::TcpStream,
    time::{self, Instant},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Error as WsError, Message, protocol::WebSocketConfig},
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const TOOL_TIMEOUT: Duration = Duration::from_secs(12);
const REQUEST_LIMIT: usize = 64 * 1024;
const MAX_IN_FLIGHT: usize = 4;
const HISTORY_LIMIT: usize = 256;

#[derive(Deserialize)]
struct Request {
    #[serde(rename = "type")]
    kind: String,
    data: Option<Invocation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invocation {
    request_id: String,
    tool_name: String,
    tool_args: Value,
}

struct Pending {
    request_id: String,
    deadline: Instant,
}

/// Entrypoint for the desktop executable's isolated node mode.
pub async fn run_node() -> Result<()> {
    run(
        &mut BufReader::new(tokio::io::stdin()),
        &mut tokio::io::stdout(),
    )
    .await
}

async fn run(
    input: &mut (impl AsyncBufRead + Unpin),
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<()> {
    let mut buffer = Vec::new();
    let HostMessage::Start { setup } = time::timeout(IO_TIMEOUT, read_frame(input, &mut buffer))
        .await??
        .context("Node setup missing")?
    else {
        bail!("Expected node setup");
    };
    validate_names(&setup.node_name, &setup.tool_name)?;
    validate_key(&setup.key)?;
    let mut endpoint = validate_endpoint(&setup.endpoint)?;
    endpoint
        .path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid Toolbox path"))?
        .pop_if_empty()
        .extend(["vcp-distributed-server", &format!("VCP_Key={}", setup.key)]);
    let mut delay = 1;
    let mut next_call = 0;
    loop {
        phase(output, Phase::Connecting).await?;
        let config = WebSocketConfig::default()
            .max_frame_size(Some(REQUEST_LIMIT))
            .max_message_size(Some(REQUEST_LIMIT))
            .max_write_buffer_size(FRAME_LIMIT * 2);
        let connect = time::timeout(
            IO_TIMEOUT,
            connect_async_with_config(endpoint.as_str(), Some(config), false),
        );
        tokio::pin!(connect);
        let connected = loop {
            tokio::select! {
                response = read_frame::<HostMessage>(input, &mut buffer) => {
                    if response?.is_none() { return Ok(()); }
                }
                result = &mut connect => break result,
            }
        };
        if let Ok(Ok((mut socket, _))) = connected {
            let started = Instant::now();
            if send(&mut socket, registration(&setup)).await.is_ok() {
                phase(output, Phase::Registered).await?;
                if !session(
                    &setup,
                    &mut socket,
                    input,
                    output,
                    &mut buffer,
                    &mut next_call,
                )
                .await?
                {
                    return Ok(());
                }
            }
            if started.elapsed() >= Duration::from_secs(15) {
                delay = 1;
            }
        } else if matches!(connected, Ok(Err(WsError::Http(ref response)))
            if matches!(response.status().as_u16(), 401 | 403))
        {
            phase(output, Phase::Rejected).await?;
            while read_frame::<HostMessage>(input, &mut buffer)
                .await?
                .is_some()
            {}
            return Ok(());
        }
        phase(output, Phase::Retrying).await?;
        let jitter = rand::random::<u64>() % 500;
        let wait = time::sleep(Duration::from_millis(delay * 1000 + jitter));
        delay = (delay * 2).min(30);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                response = read_frame::<HostMessage>(input, &mut buffer) => {
                    if response?.is_none() { return Ok(()); }
                }
                _ = &mut wait => break,
            }
        }
    }
}

async fn phase(output: &mut (impl AsyncWrite + Unpin), phase: Phase) -> Result<()> {
    time::timeout(
        IO_TIMEOUT,
        write_frame(output, &NodeMessage::Phase { phase }),
    )
    .await?
}

async fn send(socket: &mut Socket, frame: Value) -> Result<()> {
    let frame = frame.to_string();
    anyhow::ensure!(
        frame.len() <= FRAME_LIMIT,
        "Toolbox response exceeds its limit"
    );
    time::timeout(IO_TIMEOUT, socket.send(Message::Text(frame.into()))).await??;
    Ok(())
}

async fn session(
    setup: &Setup,
    socket: &mut Socket,
    input: &mut (impl AsyncBufRead + Unpin),
    output: &mut (impl AsyncWrite + Unpin),
    buffer: &mut Vec<u8>,
    next_call: &mut u64,
) -> Result<bool> {
    let mut pending = HashMap::<u64, Pending>::new();
    let mut seen = VecDeque::<String>::new();
    let mut heartbeat = Instant::now() + Duration::from_secs(25);
    let mut last_received = Instant::now();
    loop {
        let deadline = pending
            .values()
            .map(|call| call.deadline)
            .min()
            .unwrap_or(heartbeat);
        let wait = time::sleep_until(deadline.min(heartbeat));
        tokio::select! {
            reply = read_frame(input, buffer) => match reply? {
                None => {
                    let _ = time::timeout(Duration::from_millis(500), socket.close(None)).await;
                    return Ok(false);
                }
                Some(HostMessage::Finished { call, result }) => {
                    if let Some(pending) = pending.remove(&call)
                        && send(socket, result_frame(&pending.request_id, result)).await.is_err() {
                        return Ok(true);
                    }
                }
                Some(HostMessage::Start { .. }) => bail!("Unexpected node setup"),
            },
            incoming = socket.next() => match incoming {
                Some(Ok(message)) => {
                    last_received = Instant::now();
                    match message {
                        Message::Text(message) => {
                            let Ok(request) = serde_json::from_str::<Request>(&message) else { continue };
                            let Some(request) = request.data.filter(|_| request.kind == "execute_tool") else { continue };
                            if request.request_id.is_empty() || request.request_id.len() > 128
                                || request.request_id.chars().any(char::is_control)
                                || seen.contains(&request.request_id)
                                || pending.values().any(|call| call.request_id == request.request_id) {
                                continue;
                            }
                            if seen.len() == HISTORY_LIMIT { seen.pop_front(); }
                            seen.push_back(request.request_id.clone());
                            let error = if request.tool_name != setup.tool_name {
                                Some("Unknown Sumi tool")
                            } else if pending.len() >= MAX_IN_FLIGHT {
                                Some("Sumi is busy")
                            } else {
                                None
                            };
                            if let Some(error) = error {
                                if send(socket, result_frame(&request.request_id, Err(error.into()))).await.is_err() {
                                    return Ok(true);
                                }
                                continue;
                            }
                            *next_call = next_call.checked_add(1).context("Node call counter exhausted")?;
                            time::timeout(IO_TIMEOUT, write_frame(output, &NodeMessage::Invoke {
                                call: *next_call, arguments: request.tool_args
                            })).await??;
                            pending.insert(*next_call, Pending {
                                request_id: request.request_id, deadline: Instant::now() + TOOL_TIMEOUT
                            });
                        }
                        Message::Ping(_) => {
                            if !matches!(time::timeout(IO_TIMEOUT, socket.flush()).await, Ok(Ok(()))) {
                                return Ok(true);
                            }
                        }
                        Message::Close(_) => return Ok(true),
                        _ => {}
                    }
                }
                _ => return Ok(true),
            },
            _ = wait => {
                let now = Instant::now();
                let expired: Vec<_> = pending.iter()
                    .filter_map(|(&call, state)| (state.deadline <= now).then_some(call)).collect();
                for call in expired {
                    let state = pending.remove(&call).expect("expired call still pending");
                    let result = Err("Completion unknown. Read current state before retrying a write.".into());
                    if send(socket, result_frame(&state.request_id, result)).await.is_err() {
                        return Ok(true);
                    }
                }
                if heartbeat <= now {
                    if now.duration_since(last_received) >= Duration::from_secs(65)
                        || !matches!(time::timeout(IO_TIMEOUT, socket.send(Message::Ping(Vec::new().into()))).await, Ok(Ok(()))) {
                        return Ok(true);
                    }
                    heartbeat = now + Duration::from_secs(25);
                }
            }
        }
    }
}

fn result_frame(request_id: &str, result: Result<Value, String>) -> Value {
    match result {
        Ok(result) => {
            json!({"type":"tool_result","data":{"requestId":request_id,"status":"success","result":result}})
        }
        Err(error) => {
            json!({"type":"tool_result","data":{"requestId":request_id,"status":"error","error":error}})
        }
    }
}

fn registration(setup: &Setup) -> Value {
    let Grants { control, replace } = setup.grants;
    let mut commands = vec![
        (
            "getPlaybackStatus",
            "Read current track and playback status from Sumi. Times are milliseconds.",
        ),
        (
            "searchSongs",
            "Search Sumi's local catalog. Parameters: query and optional limit (1–100). Returns trackId for selection.",
        ),
        (
            "getTrackDetails",
            "Read local track details by trackId from searchSongs or getQueue.",
        ),
        (
            "getQueue",
            "Read queue entries in playback order. Optional offset and limit (1–50). Defaults to the current item. Use nextOffset to continue.",
        ),
    ];
    if control {
        commands.extend([
            ("resume", "Resume playback."),
            ("pause", "Pause playback."),
            ("stop", "Stop playback."),
            ("nextTrack", "Advance immediately to the next track."),
            ("previousTrack", "Go to the previous track."),
            ("seek", "Seek the current track. Pass positionMs, a nonnegative number in milliseconds."),
            ("addToQueue", "Append the trackId to the end of the queue. Current playback continues."),
            ("playNext", "Place the trackId immediately after the current item, without interrupting playback. If there is no current item, place it at the front."),
        ]);
    }
    if replace {
        commands.push(("replaceQueueAndPlay", "Replace the entire Sumi queue, including all upcoming tracks, and play the selected trackId immediately. Use only when the user intends to replace the entire queue."));
    }
    let commands: Vec<_> = commands.into_iter().map(|(command, description)| {
        let args = match command {
            "searchSongs" => ",\nquery:「始」宇多田ヒカル「末」",
            "getTrackDetails" | "addToQueue" | "playNext" | "replaceQueueAndPlay" => ",\ntrackId:「始」<trackId from searchSongs>「末」",
            "seek" => ",\npositionMs:「始」30000「末」",
            _ => "",
        };
        json!({"command": command, "description": description, "example": format!(
            "<<<[TOOL_REQUEST]>>>\ntool_name:「始」{}「末」,\ncommand:「始」{command}「末」{args}\n<<<[END_TOOL_REQUEST]>>>",
            setup.tool_name
        )})
    }).collect();
    json!({"type":"register_tools","data":{"serverName":setup.node_name,"tools":[{
        "name": setup.tool_name,
        "displayName": format!("Sumi · {}", setup.node_name),
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Search and control the Sumi desktop music player.",
        "pluginType": "synchronous",
        "entryPoint": {"command":"sumi-vcp-node"},
        "communication": {"protocol":"stdio","timeout":20000},
        "capabilities":{"invocationCommands":commands}
    }]}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncWriteExt, BufReader, duplex, split},
        net::TcpListener,
    };
    use tokio_tungstenite::{
        accept_hdr_async,
        tungstenite::handshake::server::{Request, Response},
    };

    #[tokio::test]
    #[expect(
        clippy::result_large_err,
        reason = "tungstenite requires its full handshake response as the callback error type"
    )]
    async fn registers_allowed_commands_and_correlates_results_across_reconnect() -> Result<()> {
        time::timeout(Duration::from_secs(12), async {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let address = listener.local_addr()?;
            let (host, child) = duplex(FRAME_LIMIT);
            let (receive, mut send_to_node) = split(host);
            let (input, mut output) = split(child);
            let mut receive = BufReader::new(receive);
            let worker = tokio::spawn(async move { run(&mut BufReader::new(input), &mut output).await });
            let mut buffer = Vec::new();
            write_frame(&mut send_to_node, &HostMessage::Start { setup: Setup {
                endpoint: format!("http://{address}/toolbox"),
                key: "fixture=key".into(),
                node_name: "Fixture device".into(),
                tool_name: "SumiMusicController_Fixture".into(),
                grants: Grants { control: true, replace: false },
            }}).await?;

            for expected_call in 1..=2 {
                let (peer, _) = listener.accept().await?;
                let mut ws = accept_hdr_async(peer, |request: &Request, response: Response| {
                    assert_eq!(request.uri().path(), "/toolbox/vcp-distributed-server/VCP_Key=fixture=key");
                    Ok(response)
                }).await?;
                let registration: Value = serde_json::from_str(ws.next().await.context("Registration missing")??.to_text()?)?;
                assert_eq!(registration["type"], "register_tools");
                let commands = registration["data"]["tools"][0]["capabilities"]["invocationCommands"].as_array().unwrap();
                assert!(commands.iter().any(|command| command["command"] == "playNext"));
                assert!(!commands.iter().any(|command| command["command"] == "replaceQueueAndPlay"));
                let invocation = json!({"type":"execute_tool","data":{
                    "requestId":"fixture","toolName":"SumiMusicController_Fixture","toolArgs":{"command":"getPlaybackStatus"}
                }}).to_string();
                ws.send(Message::Text(invocation.clone().into())).await?;
                ws.send(Message::Text(invocation.into())).await?;
                let call = loop {
                    if let Some(NodeMessage::Invoke { call, arguments }) = read_frame(&mut receive, &mut buffer).await? {
                        assert_eq!(arguments, json!({"command":"getPlaybackStatus"}));
                        break call;
                    }
                };
                assert_eq!(call, expected_call);
                write_frame(&mut send_to_node, &HostMessage::Finished { call, result: Ok(json!({"isPlaying":false})) }).await?;
                let result: Value = serde_json::from_str(ws.next().await.context("Result missing")??.to_text()?)?;
                assert_eq!(result["data"]["requestId"], "fixture");
                assert_eq!(result["data"]["result"], json!({"isPlaying":false}));
                assert!(time::timeout(Duration::from_millis(50), read_frame::<NodeMessage>(&mut receive, &mut buffer)).await.is_err());
                ws.close(None).await?;
            }
            send_to_node.shutdown().await?;
            worker.await??;
            Ok(())
        }).await?
    }
}
