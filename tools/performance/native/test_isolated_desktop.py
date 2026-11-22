import json
import os
from pathlib import Path
import sys
import tempfile
import unittest


@unittest.skipUnless(os.name == "nt", "Windows desktop ownership")
class IsolatedDesktopTests(unittest.TestCase):
    def setUp(self):
        from isolated_desktop import run

        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.receipt = Path(directory.name) / "receipt.json"
        self.run_child = lambda source, timeout=10: run([sys.executable, "-c", source], self.receipt, timeout)

    def test_collector_and_grandchild_inherit_real_inactive_desktop(self):
        probe = (
            "import win32api, win32service; print(win32service.GetUserObjectInformation("
            "win32service.GetThreadDesktop(win32api.GetCurrentThreadId()), 2), flush=True)"
        )
        source = (
            f"{probe}; import subprocess, sys; subprocess.run([sys.executable, '-c', {probe!r}], check=True)"
        )
        self.assertEqual(self.run_child(source), 0)
        receipt = json.loads(self.receipt.read_text())
        self.assertEqual(
            self.receipt.with_suffix(".json.log").read_text().splitlines(), [receipt["desktop"]] * 2
        )
        self.assertNotEqual(receipt["desktop"], receipt["input_desktop_before"])
        self.assertFalse(receipt["switched_to_desktop"])
        with self.assertRaises(FileExistsError):
            self.run_child("pass")

    def test_fast_collector_cannot_orphan_a_child_and_pass(self):
        import psutil

        self.assertEqual(
            self.run_child(
                "import subprocess, sys; print(subprocess.Popen("
                "[sys.executable, '-c', 'import time; time.sleep(30)']).pid)"
            ),
            1,
        )
        pid = int(self.receipt.with_suffix(".json.log").read_text())
        receipt = json.loads(self.receipt.read_text())
        self.assertIn(pid, receipt["terminated_pids"])
        self.assertEqual(receipt["remaining_descendants"], [])
        self.assertFalse(psutil.pid_exists(pid))

    def test_timeout_and_nonzero_exit_write_failure(self):
        for source, timeout, message in (
            ("import time; time.sleep(30)", 0.2, "TimeoutError"),
            ("raise SystemExit(7)", 10, "exited 7"),
        ):
            with self.subTest(source=source):
                self.receipt = self.receipt.with_name(f"receipt-{timeout}.json")
                self.assertEqual(self.run_child(source, timeout), 1)
                result = json.loads(self.receipt.read_text())
                self.assertIn(message, result["error"])
                self.assertEqual(result["status"], "failed")
                self.assertEqual(result["remaining_descendants"], [])
