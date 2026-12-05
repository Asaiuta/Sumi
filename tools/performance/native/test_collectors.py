"""Windows collector failure paths; no ETW session or application required."""

import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch


@unittest.skipUnless(os.name == "nt", "Windows collector module")
class CollectorTests(unittest.TestCase):
    def test_etw_access_denied_stays_unavailable(self):
        from capture import PresentMon

        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            binary = path / "presentmon.exe"
            binary.write_bytes(b"test executable identity")
            process = Mock(returncode=6)
            process.poll.return_value = 6
            with patch("capture.subprocess.Popen", return_value=process), patch("capture.time.sleep"):
                collector = PresentMon(binary, 42, path, 1)
            collector.log.write("error: failed to start trace session: access denied.\n".encode("utf-16"))
            result = collector.finish(1, 2, 60, True)
            self.assertEqual(result["status"], "unavailable")
            self.assertIn("ETW access denied", result["reason"])
            self.assertEqual(result["exit_code"], 6)
            self.assertNotIn("--stop_existing_session", result["command"])
            self.assertTrue(result["session"].startswith("SumiPerf-"))
            self.assertIsNone(collector.log)

    def test_measure_failure_releases_gpu_and_owned_trace(self):
        from capture import measure

        window = Mock()
        window.metadata.return_value = {}
        gpu, trace = Mock(), Mock()
        with (
            tempfile.TemporaryDirectory() as directory,
            patch("capture.GpuCounters", return_value=gpu),
            patch("capture.PresentMon", return_value=trace),
            patch("capture.private_working_set", side_effect=OSError("process exited")),
        ):
            with self.assertRaises(OSError):
                measure(Path(directory) / "sample", {"ui": 42}, window, 1, 0.5)
        trace.stop.assert_called_once()
        gpu.close.assert_called_once()

    def test_icon_mask_rejects_unchanged_icon_despite_background_change(self):
        from input_probe import masked_error
        from PIL import Image, ImageDraw

        initial = Image.new("L", (22, 22), 20)
        target = initial.copy()
        ImageDraw.Draw(target).rectangle((8, 5, 11, 17), fill=240)
        mask = Image.new("L", target.size, 0)
        ImageDraw.Draw(mask).rectangle((8, 5, 11, 17), fill=255)
        ripple = Image.new("L", target.size, 150)
        ImageDraw.Draw(ripple).rectangle((8, 5, 11, 17), fill=20)
        self.assertEqual(masked_error(target, target, mask), 0)
        self.assertEqual(masked_error(ripple, target, mask), masked_error(initial, target, mask))


if __name__ == "__main__":
    unittest.main()
