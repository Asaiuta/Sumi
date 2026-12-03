"""Owned native child processes and local PCM workloads."""

import json
import os
from pathlib import Path
import subprocess
import wave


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
