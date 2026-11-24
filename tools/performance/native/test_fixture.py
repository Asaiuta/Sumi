import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import ProxyHandler, build_opener

from fixture import OwnedChild, UiFixture, generate_silence, start_app


class FixtureTests(unittest.TestCase):
    @patch("fixture.OwnedChild")
    def test_application_fixture_uses_sumi_environment_names(self, child):
        endpoint = type("EndpointFixture", (), {"origin": "http://127.0.0.1:3100", "token": "token"})()
        directory = Path("fixture-app")
        start_app("sumi-desktop-gpui.exe", directory, endpoint)
        self.assertEqual(
            child.call_args.kwargs["env"],
            {
                "SUMI_AUDIO_ORIGIN": endpoint.origin,
                "SUMI_AUDIO_TOKEN": endpoint.token,
                "SUMI_DATA_DIR": str((directory / "data").resolve()),
            },
        )

    def test_auth_and_state_mutation_are_owned_loopback_only(self):
        fixture = UiFixture()
        try:
            unauthenticated = build_opener(ProxyHandler({}))
            with self.assertRaises(HTTPError) as failure:
                unauthenticated.open(fixture.endpoint.origin + "/domain/playback/state")
            self.assertEqual(failure.exception.code, 401)
            self.assertFalse(fixture.endpoint.state()["is_playing"])
            fixture.endpoint.request("/domain/playback/play", {})
            self.assertTrue(fixture.endpoint.state()["is_playing"])
            fixture.endpoint.request("/domain/playback/pause", {})
            fixture.endpoint.request("/domain/playback/seek", {"position": 12.5})
            self.assertEqual(fixture.endpoint.state()["current_time"], 12.5)
            with self.assertRaises(ValueError):
                fixture.endpoint.request("//example.com/")
            with self.assertRaises(HTTPError) as missing:
                fixture.endpoint.request("/not-implemented")
            self.assertEqual(missing.exception.code, 404)
        finally:
            fixture.close()
        self.assertFalse(fixture.thread.is_alive())

    def test_lyric_workload_dimensions(self):
        fixture = UiFixture()
        try:
            self.assertEqual(len(fixture.lyrics[False]), 40)
            self.assertEqual(len(fixture.lyrics[True]), 1000)
            self.assertTrue(all(len(line["words"]) == 51 for line in fixture.lyrics[True]))
        finally:
            fixture.close()

    def test_owned_child_cleanup_and_output_reuse_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "child"
            child = OwnedChild(Path(sys.executable), path, args=("-c", "import time; time.sleep(30)"))
            try:
                with self.assertRaises(FileExistsError):
                    OwnedChild(Path(sys.executable), path)
            finally:
                child.close()
            self.assertIsNotNone(child.process.poll())
            self.assertTrue(json.loads((path / "exit.json").read_text())["terminated_by_harness"])
            child.close()

    def test_missing_executable_closes_logs(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "child"
            with self.assertRaises(OSError):
                OwnedChild(Path(directory) / "missing.exe", path)
            # Windows refuses replacing an open file; this exercises failure cleanup.
            (path / "stdout.log").unlink()
            (path / "stderr.log").unlink()

    def test_failed_graceful_request_still_reaps_owned_child(self):
        with tempfile.TemporaryDirectory() as directory:
            child = OwnedChild(
                Path(sys.executable), Path(directory) / "child", args=("-c", "import time; time.sleep(30)")
            )

            def failed_request():
                raise OSError("shutdown transport failed")

            # Bound the failure test without waiting for the real shutdown grace.
            import subprocess

            original_wait = child.process.wait
            with patch.object(
                child.process, "wait", side_effect=[subprocess.TimeoutExpired("child", 15), None]
            ):
                child.close(failed_request)
            original_wait(timeout=5)
            self.assertIsNotNone(child.process.poll())
            self.assertTrue(child.exit["terminated_by_harness"])
            self.assertIn("shutdown transport failed", child.exit["graceful_error"])

    def test_silent_wav_is_finite_and_refuses_existing_directory(self):
        import wave

        with tempfile.TemporaryDirectory() as directory:
            path = generate_silence(Path(directory) / "music", 1)
            with wave.open(str(path)) as stream:
                self.assertEqual(stream.getnframes(), 48000)
                self.assertEqual(stream.getsampwidth(), 2)
                self.assertEqual(set(stream.readframes(48000)), {0})
            with self.assertRaises(FileExistsError):
                generate_silence(path.parent, 1)


if __name__ == "__main__":
    unittest.main()
