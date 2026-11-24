"""Owned loopback workloads and child processes. Never attaches to user data."""

import base64
import hashlib
import io
import json
import os
from pathlib import Path
import secrets
import socket
import struct
import subprocess
import threading
import time
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener
import wave

from PIL import Image, ImageDraw


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise RuntimeError("fixture HTTP redirects are forbidden")


class Endpoint:
    def __init__(self, port, token):
        self.origin = f"http://127.0.0.1:{port}"
        self.token = token
        self.opener = build_opener(ProxyHandler({}), NoRedirect())

    def request(self, path, body=None, timeout=5):
        if not path.startswith("/") or path.startswith("//"):
            raise ValueError("endpoint path must remain on owned loopback origin")
        data = json.dumps(body).encode() if body is not None else None
        request = Request(
            self.origin + path,
            data=data,
            headers={"Authorization": "Bearer " + self.token, "Content-Type": "application/json"},
        )
        with self.opener.open(request, timeout=timeout) as response:
            raw = response.read(32 * 1024 * 1024 + 1)
        if len(raw) > 32 * 1024 * 1024:
            raise RuntimeError("fixture response exceeds 32 MiB")
        value = json.loads(raw)
        if value.get("status") == "error":
            raise RuntimeError(f"{path}: {value}")
        return value

    def state(self):
        return self.request("/domain/playback/state")["state"]


class OwnedChild:
    def __init__(self, binary, directory, env=None, args=()):
        if os.environ.get("CODEX_ACCEPTANCE_DESKTOP"):
            from windows import require_isolated_desktop

            require_isolated_desktop()
        self.directory = Path(directory)
        self.directory.mkdir(parents=True, exist_ok=False)
        self.stdout = open(self.directory / "stdout.log", "wb")
        self.stderr = open(self.directory / "stderr.log", "wb")
        self.process = None
        self.exit = None
        try:
            self.process = subprocess.Popen(
                [str(binary), *args],
                cwd=self.directory,
                env={**os.environ, **(env or {})},
                stdout=self.stdout,
                stderr=self.stderr,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
        except BaseException:
            self.stdout.close()
            self.stderr.close()
            raise

    def close(self, graceful=None):
        if self.exit is not None:
            return
        forced = False
        graceful_error = None
        try:
            if self.process.poll() is None:
                if graceful:
                    try:
                        graceful()
                    except Exception as error:
                        graceful_error = f"{type(error).__name__}: {error}"
                    # Shutdown may close its HTTP connection before a response.
                    # The actual process exit, not that transport race, decides
                    # whether forceful cleanup is necessary.
                    try:
                        self.process.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        pass
                if self.process.poll() is None:
                    forced = True
                    self.process.terminate()
                    try:
                        self.process.wait(timeout=8)
                    except subprocess.TimeoutExpired:
                        self.process.kill()
                        self.process.wait(timeout=5)
        finally:
            self.exit = dict(pid=self.process.pid, code=self.process.poll(), terminated_by_harness=forced)
            if graceful_error:
                self.exit["graceful_error"] = graceful_error
            self.stdout.close()
            self.stderr.close()
            (self.directory / "exit.json").write_text(json.dumps(self.exit, indent=2), encoding="utf-8")


class UiFixture:
    """A deterministic clock/library, not real audio playback."""

    def __init__(self):
        self.lock = threading.RLock()
        self.stopped = threading.Event()
        self.playing, self.track, self.position = False, 0, 0.0
        self.anchor, self.serial = time.perf_counter(), 1
        self.requests = Counter()
        self.token = secrets.token_hex(32)
        self.tracks = [
            dict(
                track_key=i + 1,
                media_id=str(i),
                file_name=f"fixture-{i}.wav",
                title=f"Fixture Track {i:03}",
                artist="Local Fixture",
                album=f"Album {i // 10:02}",
                duration_secs=3600.0,
                sample_rate=48000,
                bits_per_sample=16,
                codec="pcm_s16le",
                size_bytes=1000000,
            )
            for i in range(200)
        ]
        self.covers = {}
        for i in range(32):
            image = Image.new("RGB", (384, 384), ((i * 29) % 255, 80 + i * 11 % 160, 70 + i * 7 % 180))
            ImageDraw.Draw(image).text((50, 170), f"LOCAL {i}", fill="white")
            buffer = io.BytesIO()
            image.save(buffer, format="PNG")
            self.covers[i] = buffer.getvalue()
        self.lyrics = {}
        for stress in (False, True):
            lines = []
            for i in range(1000 if stress else 40):
                text = "月明かり静かな夜色ゆっくり照らして" * 3 if stress else f"Local lyric line {i:02}"
                words = (
                    [
                        dict(
                            text=ch,
                            start_time=i * 5 + j * 5 / len(text),
                            end_time=i * 5 + (j + 1) * 5 / len(text),
                        )
                        for j, ch in enumerate(text)
                    ]
                    if stress
                    else []
                )
                lines.append(dict(time=float(i * 5), end_time=float((i + 1) * 5), text=text, words=words))
            self.lyrics[stress] = lines
        owner = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def response(self, value, mime="application/json", status=200):
                raw = value if isinstance(value, bytes) else json.dumps(value).encode()
                self.send_response(status)
                self.send_header("Content-Type", mime)
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(raw)
                self.close_connection = True

            def do_GET(self):
                try:
                    self.dispatch()
                except (BrokenPipeError, ConnectionResetError):
                    self.close_connection = True

            do_POST = do_GET
            do_DELETE = do_GET

            def dispatch(self):
                parsed = urlparse(self.path)
                path = parsed.path
                if not secrets.compare_digest(self.headers.get("Authorization", ""), "Bearer " + owner.token):
                    return self.response(dict(status="error", message="unauthorized"), status=401)
                with owner.lock:
                    owner.requests[f"{self.command} {path}"] += 1
                if path == "/ws":
                    return self.websocket()
                length = int(self.headers.get("Content-Length", "0"))
                if length > 65536:
                    return self.response(dict(status="error"), status=413)
                body = json.loads(self.rfile.read(length) or b"{}")
                values = {
                    "/domain/library/track_summaries": dict(
                        revision="native-fixture-v1",
                        total_count=200,
                        total_size_bytes=200000000,
                        tracks=owner.tracks,
                    ),
                    "/domain/library/roots": dict(roots=[]),
                    "/domain/current_lyrics": dict(lyrics=owner.lyrics[owner.track >= 100]),
                    "/domain/library/likes": dict(media_ids=[]),
                    "/domain/listening/activity": dict(
                        activity=dict(today="2026-11-10", daily=[], hourly=[], albums=[], artists=[])
                    ),
                    "/domain/listening/top_tracks": dict(tracks=[]),
                    "/domain/ncm/accounts": dict(accounts=[], active_user_id=None),
                    "/domain/queue": dict(
                        queue=[
                            dict(
                                entry_id=i + 1,
                                source_path=f"fixture-{i}.wav",
                                title=f"Fixture Track {i:03}",
                                media_id=str(i),
                                duration_secs=3600.0,
                            )
                            for i in range(20)
                        ]
                    ),
                }
                if path in values:
                    return self.response(dict(status="success", **values[path]))
                if path == "/domain/media_items/cover_art":
                    index = int(parse_qs(parsed.query).get("media_id", ["0"])[0]) % 32
                    return self.response(owner.covers[index], "image/png")
                if path == "/domain/playback/play":
                    owner.change(playing=True)
                elif path == "/domain/playback/pause":
                    owner.change(playing=False)
                elif path == "/domain/playback/seek":
                    owner.change(position=body["position"])
                elif path == "/domain/library/queue_from_media_ids":
                    owner.change(track=int(body["start_media_id"]), playing=True)
                elif path != "/domain/playback/state":
                    return self.response(
                        dict(status="error", message="unsupported fixture route"), status=404
                    )
                self.response(dict(status="success", state=owner.state()))

            def websocket(self):
                key = self.headers.get("Sec-WebSocket-Key", "")
                accept = base64.b64encode(
                    hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()
                ).decode()
                self.send_response(101)
                self.send_header("Upgrade", "websocket")
                self.send_header("Connection", "Upgrade")
                self.send_header("Sec-WebSocket-Accept", accept)
                self.end_headers()
                last, last_playing = -1, None
                self.connection.settimeout(2)
                while not owner.stopped.wait(0.1):
                    with owner.lock:
                        state = owner.state()
                        if last != owner.serial:
                            event = dict(type="track_changed", **state)
                            last = owner.serial
                        elif last_playing != state["is_playing"]:
                            event = dict(
                                type="play" if state["is_playing"] else "pause",
                                position=state["current_time"],
                            )
                        elif state["is_playing"]:
                            event = dict(type="position", position=state["current_time"])
                        else:
                            continue
                        last_playing = state["is_playing"]
                    raw = json.dumps(event).encode()
                    header = (
                        bytes([129, len(raw)])
                        if len(raw) < 126
                        else bytes([129, 126]) + struct.pack("!H", len(raw))
                    )
                    self.wfile.write(header + raw)
                    self.wfile.flush()
                self.close_connection = True

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.endpoint = Endpoint(self.server.server_port, self.token)

    def state(self):
        with self.lock:
            position = self.position + (time.perf_counter() - self.anchor if self.playing else 0)
            return dict(
                is_playing=self.playing,
                current_time=position,
                duration=3600.0,
                file_path=f"fixture-{self.track}.wav",
                media_id=str(self.track),
                title=f"Fixture Track {self.track:03}",
                artist="Local Fixture",
                album=f"Album {self.track // 10:02}",
                volume=0.7,
                repeat_mode="off",
                shuffle_mode="off",
                has_cover_art=True,
            )

    def change(self, playing=None, track=None, position=None):
        with self.lock:
            self.position = self.state()["current_time"]
            self.anchor = time.perf_counter()
            if playing is not None:
                self.playing = playing
            if track is not None:
                self.track, self.position = track, 0.0
                self.serial += 1
            if position is not None:
                self.position = position

    def close(self):
        self.stopped.set()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=3)


def start_app(binary, directory, endpoint):
    return OwnedChild(
        binary,
        directory,
        env=dict(
            SUMI_AUDIO_ORIGIN=endpoint.origin,
            SUMI_AUDIO_TOKEN=endpoint.token,
            SUMI_DATA_DIR=str((Path(directory) / "data").resolve()),
        ),
    )


def start_audio(binary, directory):
    directory = Path(directory)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = secrets.token_hex(32)
    data = directory / "data"
    env = dict(
        AUDIO_API_TOKEN=token,
        AUDIO_APP_ROOT_PID=str(os.getpid()),
        AUDIO_APP_DATA_DIR=str(data),
        APP_DATA=str(data),
        AUDIO_CACHE_DIR=str(data / "cache"),
        AUDIO_LOG_DIR=str(data / "logs"),
        AUDIO_SETTINGS_PATH=str(data / "audio_settings.json"),
        AUDIO_APP_DB_PATH=str(data / "app.db"),
        LOUDNESS_DB_PATH=str(data / "loudness.db"),
    )
    child = OwnedChild(binary, directory, env=env, args=("--port", str(port)))
    endpoint = Endpoint(port, token)
    try:
        deadline = time.perf_counter() + 30
        while time.perf_counter() < deadline:
            if child.process.poll() is not None:
                raise RuntimeError(f"audio service exited {child.process.returncode}; see stderr.log")
            try:
                endpoint.state()
                return child, endpoint
            except OSError:
                time.sleep(0.1)
        raise TimeoutError("owned audio service readiness")
    except BaseException:
        child.close()
        raise


def generate_silence(directory, seconds):
    directory = Path(directory)
    directory.mkdir(exist_ok=False)
    path = directory / "silence.wav"
    with wave.open(str(path), "wb") as stream:
        stream.setnchannels(1)
        stream.setsampwidth(2)
        stream.setframerate(48000)
        for _ in range(seconds):
            stream.writeframesraw(bytes(48000 * 2))
    lines = [
        f"[{i // 60:02}:{i % 60:02}.00]Local silent audio line {i // 5:03}" for i in range(0, seconds, 5)
    ]
    path.with_suffix(".lrc").write_text("\n".join(lines), encoding="utf-8")
    return path


def generate_audio_workload(directory, seconds):
    """Two actual PCM tracks; the second contains deterministic word-timed YRC."""
    import shutil

    plain = generate_silence(directory, seconds)
    timed = plain.with_name("timed.wav")
    shutil.copy2(plain, timed)
    text = "月明かり静かな夜色ゆっくり照らして" * 3
    lines = []
    for index in range(1000):
        start = index * 5000
        words = "".join(
            f"({start + word * 5000 // len(text)},{(word + 1) * 5000 // len(text) - word * 5000 // len(text)},0){char}"
            for word, char in enumerate(text)
        )
        lines.append(f"[{start},5000]{words}")
    timed.with_suffix(".yrc").write_text("\n".join(lines), encoding="utf-8")
    return plain, timed
