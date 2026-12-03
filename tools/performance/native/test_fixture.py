import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

from fixture import OwnedChild, generate_silence


class FixtureTests(unittest.TestCase):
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
