"""Own an AB probe with frozen artifacts and optional loopback HTTP Range audio."""

import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import shutil
import threading

from capture import sha256, write_json
from shared_resume import supervise


@contextmanager
def audio_source(audio, remote):
    if not remote:
        yield str(audio), []
        return
    requests = []
    size = audio.stat().st_size

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_HEAD(self):
            self.reply(False)

        def do_GET(self):
            self.reply(True)

        def reply(self, body):
            if self.path != "/fixture.wav":
                self.send_error(404)
                return
            header = self.headers.get("Range")
            start, end, status = 0, size - 1, 200
            if header:
                match = re.fullmatch(r"bytes=(\d+)-(\d*)", header)
                if not match:
                    self.send_error(416)
                    return
                start = int(match[1])
                end = min(int(match[2]), end) if match[2] else end
                if start > end:
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{size}")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                status = 206
            requests.append(dict(method=self.command, range=header, start=start, end=end, status=status))
            self.send_response(status)
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Type", "audio/wav")
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Connection", "close")
            if status == 206:
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            self.end_headers()
            self.close_connection = True
            if body:
                try:
                    with audio.open("rb") as stream:
                        stream.seek(start)
                        remaining = end - start + 1
                        while remaining:
                            chunk = stream.read(min(65536, remaining))
                            if not chunk:
                                break
                            self.wfile.write(chunk)
                            remaining -= len(chunk)
                except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                    pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    owner = threading.Thread(target=server.serve_forever, daemon=True)
    owner.start()
    try:
        yield f"http://127.0.0.1:{server.server_port}/fixture.wav", requests
    finally:
        server.shutdown()
        server.server_close()
        owner.join(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "audio", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--a", type=float, default=2.0)
    parser.add_argument("--b", type=float, required=True)
    parser.add_argument("--window-mib", type=int, default=128)
    parser.add_argument("--laps", type=int, default=3)
    parser.add_argument("--mode", choices=("resident", "source"), default="resident")
    remote = parser.add_mutually_exclusive_group()
    remote.add_argument("--http", action="store_true")
    remote.add_argument("--source-url", help="Pinned public HTTP(S) source matching --audio")
    args = parser.parse_args()
    binary, audio, out = args.binary.resolve(), args.audio.resolve(), args.out.resolve()
    if not binary.is_file() or not audio.is_file() or args.b <= args.a or args.laps <= 0:
        parser.error("regular binary/audio files and a positive loop span/lap count required")
    out.mkdir(parents=True, exist_ok=False)
    bins = out / "bin"
    bins.mkdir()
    frozen = bins / binary.name
    digest = sha256(binary)
    shutil.copy2(binary, frozen)
    if digest != sha256(frozen) or digest != sha256(binary):
        raise RuntimeError("binary changed while freezing")
    dlls = {}
    for dll in binary.parent.glob("*.dll"):
        shutil.copy2(dll, bins / dll.name)
        dlls[dll.name] = sha256(bins / dll.name)
    shutil.copy2(__file__, out / "collector.py")
    report = dict(status="running", binary_sha256=digest, audio_sha256=sha256(audio), runtime_dlls=dlls)
    try:
        with audio_source(audio, args.http) as (source, requests):
            source = args.source_url or source
            command = [
                str(frozen),
                str(out / "run"),
                source,
                str(args.a),
                str(args.b),
                str(args.window_mib),
                str(args.laps),
                args.mode,
            ]
            limits = dict(startup=30, measurement=90 + (args.b - args.a + 10) * args.laps, shutdown=30)
            report.update(command=command, limits=limits)
            write_json(out / "collector.json", report)
            report.update(supervise(command, out, out / "run", limits))
            write_json(out / "http-requests.json", requests)
        result_file = out / "run" / "result.json"
        result = json.loads(result_file.read_text("utf-8")) if result_file.exists() else None
        report["probe_result"] = result
        report["identity_unchanged"] = digest == sha256(frozen) and report["audio_sha256"] == sha256(audio)
        report["status"] = (
            "scoped_pass"
            if (
                report["exit_code"] == 0
                and report["timed_out_phase"] is None
                and report["identity_unchanged"]
                and result
                and result["status"] == "scoped_pass"
                and result["laps"] == args.laps
            )
            else "failed"
        )
    except BaseException as error:
        report.update(status="failed", collector_error=repr(error))
        raise
    finally:
        write_json(out / "collector.json", report)
    print(json.dumps(report, ensure_ascii=False), flush=True)
    return 0 if report["status"] == "scoped_pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
