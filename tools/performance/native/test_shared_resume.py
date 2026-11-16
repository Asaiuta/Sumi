"""Exercise lifecycle timeouts with owned child processes, without audio hardware."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

from shared_resume import supervise


class LifecycleTests(unittest.TestCase):
    def check_timeout(self, phase, setup):
        with tempfile.TemporaryDirectory() as temporary:
            out = Path(temporary)
            program = "from pathlib import Path; import time; " + setup + "time.sleep(5)"
            limits = dict(startup=2, measurement=2, shutdown=2)
            limits[phase] = .2
            result = supervise([sys.executable, "-c", program], out, out / "run", limits)
            self.assertEqual(result["timed_out_phase"], phase)
            self.assertNotEqual(result["exit_code"], 0)
            evidence = json.loads((out / "timeout.json").read_text(encoding="utf-8"))
            self.assertFalse(evidence["normal_shutdown"])
            self.assertEqual(evidence["phase"], phase)
            self.assertLess(result["elapsed_seconds"], 4)

    def test_startup_that_never_replies_is_reaped(self):
        self.check_timeout("startup", "")

    def test_measurement_stall_is_reaped(self):
        self.check_timeout("measurement", "Path('run').mkdir(); Path('run/started.json').write_text('{}'); ")

    def test_successful_measurement_does_not_hide_shutdown_stall(self):
        self.check_timeout("shutdown", "Path('run').mkdir(); Path('run/started.json').write_text('{}'); Path('run/run-result.json').write_text('{}'); ")

    def test_normal_child_exit_is_preserved(self):
        with tempfile.TemporaryDirectory() as temporary:
            out = Path(temporary)
            result = supervise([sys.executable, "-c", "print('finished')"], out, out / "run",
                               dict(startup=2, measurement=2, shutdown=2))
            self.assertEqual(result["exit_code"], 0)
            self.assertIsNone(result["timed_out_phase"])
            self.assertIn("finished", (out / "process.log").read_text())


if __name__ == "__main__":
    unittest.main()
