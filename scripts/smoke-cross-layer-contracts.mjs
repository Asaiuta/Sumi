import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const executable = path.resolve(process.argv[2] ?? path.join(root, "target/debug/audio_server.exe"));
const evidenceParent = path.join(root, ".tmp");
await mkdir(evidenceParent, { recursive: true });
const dataDir = await mkdtemp(path.join(evidenceParent, "contract-smoke-"));
const reservation = createServer();
reservation.listen(0, "127.0.0.1");
await once(reservation, "listening");
const port = reservation.address().port;
await new Promise((resolve, reject) => reservation.close((error) => error ? reject(error) : resolve()));
const token = randomBytes(24).toString("hex");
const base = `http://127.0.0.1:${port}`;
const child = spawn(executable, ["--port", String(port)], {
  cwd: dataDir,
  windowsHide: true,
  stdio: ["ignore", "ignore", "pipe"],
  env: {
    ...process.env,
    AUDIO_API_TOKEN: token,
    AUDIO_APP_ROOT_PID: String(process.pid),
    AUDIO_APP_DATA_DIR: dataDir,
    APP_DATA: dataDir,
    AUDIO_CACHE_DIR: path.join(dataDir, "cache"),
    AUDIO_LOG_DIR: path.join(dataDir, "logs"),
    AUDIO_SETTINGS_PATH: path.join(dataDir, "audio_settings.json"),
    AUDIO_APP_DB_PATH: path.join(dataDir, "app.db"),
    LOUDNESS_DB_PATH: path.join(dataDir, "loudness.db")
  }
});
let launchError;
child.on("error", (error) => { launchError = error; });
let stderr = "";
child.stderr.on("data", (chunk) => { stderr = (stderr + chunk.toString()).slice(-8192); });
const exited = new Promise((resolve) => child.once("close", resolve));
const events = [];
let socket;
const report = { dataDir: path.relative(root, dataDir), checks: [], pass: false };

const request = async (route, body) => {
  const response = await fetch(`${base}${route}`, {
    method: body === undefined ? "GET" : "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(2000)
  });
  assert.equal(response.status, 200, `${route}: ${response.status}`);
  return response.json();
};

const until = async (read, label, timeout = 15000) => {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (launchError) throw launchError;
    assert.equal(child.exitCode, null, `server exited during ${label}: ${stderr}`);
    const result = await read();
    if (result) return result;
    await delay(100);
  }
  throw new Error(`Timed out: ${label}`);
};
const snapshotEvent = (predicate, label) => until(() => events.find(predicate), label);

try {
  await until(async () => {
    try { return await request("/domain/playback/state"); } catch { return false; }
  }, "authenticated readiness");
  assert.equal((await fetch(`${base}/domain/playback/state`, { signal: AbortSignal.timeout(2000) })).status, 401);
  assert.equal((await fetch(`${base}/state`, { headers: { Authorization: `Bearer ${token}` }, signal: AbortSignal.timeout(2000) })).status, 404);
  report.checks.push("authenticated readiness 200; unauthenticated 401; removed /state 404");

  socket = new WebSocket(`ws://127.0.0.1:${port}/ws`, [`bearer.${token}`]);
  socket.addEventListener("message", ({ data }) => {
    const event = JSON.parse(data);
    if (event.type === "audio_settings_changed") events.push(event.snapshot);
  });
  const initial = await snapshotEvent(() => true, "initial settings snapshot");
  const preview = await request("/audio_settings/preview", {
    session_id: "smoke-expiry", seq: 1, settings: { volume: 0.2 }
  });
  await snapshotEvent((snapshot) => snapshot.state_revision === preview.snapshot.state_revision, "preview event");
  const expired = await snapshotEvent((snapshot) =>
    snapshot.state_revision > preview.snapshot.state_revision && !snapshot.active_preview,
  "supervisor expiry event without HTTP polling");
  assert.equal(expired.effective.volume, initial.desired.volume);
  report.checks.push("WS initial snapshot, preview, and autonomous expiry");

  const committed = await request("/audio_settings/commit", {
    base_revision: expired.revision,
    settings: { volume: 0, device_id: null, exclusive_mode: false, target_samplerate: null,
      use_cache: true, preemptive_resample: false, streaming_first_buffer: false }
  });
  assert.equal(committed.snapshot.apply_status.use_cache.state, "next_track");
  assert.equal(committed.snapshot.apply_status.device_id.state, "restart_output");
  await snapshotEvent((snapshot) => snapshot.revision === committed.snapshot.revision, "commit event");

  // Silent PCM exercises real decoder/output lifecycles without audible playback.
  const wave = Buffer.alloc(44 + 48000 * 2 * 2 * 4);
  wave.write("RIFF", 0); wave.writeUInt32LE(wave.length - 8, 4); wave.write("WAVEfmt ", 8);
  wave.writeUInt32LE(16, 16); wave.writeUInt16LE(1, 20); wave.writeUInt16LE(2, 22);
  wave.writeUInt32LE(48000, 24); wave.writeUInt32LE(192000, 28);
  wave.writeUInt16LE(4, 32); wave.writeUInt16LE(16, 34);
  wave.write("data", 36); wave.writeUInt32LE(wave.length - 44, 40);
  const track = path.join(dataDir, "silence.wav");
  await writeFile(track, wave);
  await request("/domain/playback/load", { path: track, autoplay: false });
  await snapshotEvent((snapshot) => snapshot.revision === committed.snapshot.revision &&
    snapshot.apply_status.use_cache.state === "applied", "decoder receipt");
  await request("/domain/playback/play", {});
  const output = await snapshotEvent((snapshot) => snapshot.revision === committed.snapshot.revision &&
    snapshot.apply_status.device_id.state !== "restart_output", "output receipt");
  assert.equal(output.apply_status.device_id.state, "applied", output.apply_status.device_id.message);
  assert.equal(output.apply_status.exclusive_mode.state, "applied");
  assert.equal((await request("/diagnostics/runtime")).snapshot.playback.streaming_v2, null);
  await request("/domain/playback/stop", {});
  report.checks.push("full-buffer load and real shared-output acknowledgements via WS");

  const streaming = await request("/audio_settings/commit", {
    base_revision: output.revision, settings: { streaming_first_buffer: true, use_cache: false }
  });
  await request("/domain/playback/load", { path: track, autoplay: true });
  await snapshotEvent((snapshot) => snapshot.revision === streaming.snapshot.revision &&
    snapshot.apply_status.streaming_first_buffer.state === "applied", "streaming decoder receipt");
  assert.ok((await request("/diagnostics/runtime")).snapshot.playback.streaming_v2);
  report.checks.push("streaming-v2 load acknowledgement via WS");
} catch (error) {
  report.error = error.message;
  throw error;
} finally {
  socket?.close();
  let forced = false;
  if (child.exitCode === null && !launchError) {
    await request("/shutdown", {}).catch(() => undefined);
    await Promise.race([exited, delay(6000, undefined, { ref: false })]);
    if (child.exitCode === null) {
      forced = true;
      child.kill();
      await exited;
    }
  }
  report.exit = { code: child.exitCode, signal: child.signalCode, forced };
  report.pass = !report.error && child.exitCode === 0 && !forced;
  await writeFile(path.join(dataDir, "report.json"), JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report, null, 2));
  if (!report.pass) process.exitCode = 1;
}
