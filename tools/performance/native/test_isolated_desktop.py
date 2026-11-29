import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch


@unittest.skipUnless(os.name == "nt", "Windows desktop ownership")
class IsolatedDesktopTests(unittest.TestCase):
    def setUp(self):
        from isolated_desktop import run

        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.receipt = Path(directory.name) / "receipt.json"
        self.run_child = lambda source, timeout=10: run([sys.executable, "-c", source], self.receipt, timeout)

    def test_foreground_mode_requires_explicit_opt_in_and_still_checks_desktop(self):
        from isolated_desktop import observe

        owned = dict(pid=42, hwnd=123, thread=9)
        receipt = dict(
            desktop=None, input_desktop_before="Default", launch_foreground=owned,
            foreground_monitor=dict(check_count=0, first=None, last=None, changes=[], dropped_changes=0),
        )
        with (
            patch("isolated_desktop.windows.foreground_owner", return_value=owned),
            patch("isolated_desktop.windows.active_input_desktop_name", return_value="Default") as desktop,
            patch("isolated_desktop.windows.thread_desktop", return_value="Default"),
            patch("isolated_desktop.members", return_value=[42]),
            patch("isolated_desktop.psutil.Process"),
        ):
            for mode in (None, "background", "isolated"):
                receipt["mode"] = mode
                with self.assertRaisesRegex(RuntimeError, "owned process became foreground"):
                    observe(receipt, object(), 0)
            receipt["mode"] = "foreground"
            observe(receipt, object(), 0)
            desktop.return_value = "Winlogon"
            with self.assertRaisesRegex(RuntimeError, "input desktop changed"):
                observe(receipt, object(), 0)

    def test_foreground_supervision_keeps_descendant_cleanup_and_mode_identity(self):
        from isolated_desktop import run

        source = (
            "import subprocess, sys, os; print(os.environ['CODEX_ACCEPTANCE_FOREGROUND'], flush=True); "
            "subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])"
        )
        self.assertEqual(run([sys.executable, "-c", source], self.receipt, 10, foreground=True), 1)
        receipt = json.loads(self.receipt.read_text())
        self.assertEqual(receipt["mode"], "foreground")
        self.assertIsNone(receipt["desktop"])
        self.assertTrue(receipt["terminated_pids"])
        self.assertEqual(receipt["remaining_descendants"], [])
        self.assertEqual(self.receipt.with_suffix(".json.log").read_text().strip(), "1")

    def test_conflicting_modes_fail_before_creating_receipt(self):
        from isolated_desktop import run

        with self.assertRaises(ValueError):
            run([sys.executable, "-c", "pass"], self.receipt, 10, background=True, foreground=True)
        self.assertFalse(self.receipt.exists())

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
