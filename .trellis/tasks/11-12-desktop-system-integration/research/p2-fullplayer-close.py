"""Narrow P2 full-player X check against the frozen p2-native-02 HMENU build.

Run with F:/Python/python.exe -B <this-file> --out <fresh-output>.
--binary may select another copy of the same frozen executable; --review-timeout
is 180 seconds by default. This is fixture-driven close-policy verification,
NOT settings input/write/persistence acceptance (settings-close-ui-05 passed 5/5).
The settings/full-player run 06 never established the full-player precondition
because foreground acquisition failed; it is not evidence of a product failure.

After actual Ctrl+Enter, the parent visually inspects 01-full-player-before-close.png
and writes <out>/01-full-player-before-close.review.json while this runner waits:
{
  "screenshot_sha256": "<result.json captures.01-full-player-before-close.sha256>",
  "reviewed": true,
  "reviewed_full_player_visible": true,
  "reviewed_full_player_close": true,
  "points": {"full_player_close": [<actual client x>, <actual client y>]}
}
The placeholders must be replaced by actual screenshot coordinates. There are no
fallback coordinates. The review is a machine gate, not another approval request.

Only fresh out/data preferences are seeded before OwnedChild launches. Existing
base preferences are preserved except close_action='quit' and
remember_close_choice=true. Startup, silence, actual keyboard/mouse, captures,
manifest freezing, HMENU selection and owned cleanup reuse the two P2 runners.
No probe close/action, user data or registry mutation is performed. Any failed
assertion stops acceptance actions and enters owned cleanup; forced cleanup never
counts as normal exit. Same-data restart proves lease availability only, then
production tray callback plus actual HMENU keyboard Quit must exit 0.
"""
import argparse
import importlib.util
import json
from pathlib import Path
import shutil
import sys
import time
import traceback

CLOSE_PATH = Path(__file__).with_name("p2-close-ui.py")
SPEC = importlib.util.spec_from_file_location("p2_fullplayer_close_ui", CLOSE_PATH)
close_ui = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = close_ui
SPEC.loader.exec_module(close_ui)
base = close_ui.base

DEFAULT_BINARY = Path(__file__).with_name("p2-native-02") / "bin/lyne-desktop-gpui.exe"
FROZEN_BINARY_SHA256 = "e55f4a7b6ff918f7ce6f9fd761d8cc75f72087a059aa0efb0fd4c18085c54f06"
CAPTURE = "01-full-player-before-close"
CHECKS = (
    "reviewed_full_player_x_quits",
    "same_data_new_primary_acquires_released_lease",
    "restarted_primary_real_hmenu_tray_quit",
)


class FullPlayerCloseHarness(close_ui.CloseUiHarness):
    def __init__(self, args):
        super().__init__(args)
        self.completed_primaries = []
        self.stage = "fixture_startup"
        self.report.update(
            scope="P2 full-player custom X with preseeded remembered Quit; same-data lease release and HMENU Quit",
            expected_checks=list(CHECKS),
            runner_sha256=base.sha(__file__),
            imported_close_runner_sha256=base.sha(CLOSE_PATH),
            settings_write_or_persistence_acceptance=False,
            prior_settings_acceptance="settings-close-ui-05: 5/5 passed; not rerun or replaced",
            prior_full_player_trial="settings run 06 did not acquire foreground/establish full-player visibility; no product-failure conclusion",
            frozen_binary_required_sha256=FROZEN_BINARY_SHA256,
            tray_backend="Frozen p2-native-02 HMENU, not the new GPUI popup",
            limitations=[
                "Only actual full-player X is exercised; system close and settings UI gates remain independent.",
                "Prelaunch fixture preferences are not a settings write or persistence test; restart observes lease availability only.",
                "Silent PCM setup proves no acoustic or engine reliability acceptance.",
                "Parent screenshot review must establish the actual full player and its X before mouse input.",
                "Foreground assistance is input preparation, not product activation evidence.",
                "Tray Quit uses the production notification callback and actual HMENU keyboard input, not physical tray hit testing.",
                "Executable hashes identify the frozen build; current checkout/source equivalence is not inferred.",
                "Owned cleanup after any failure is recovery only and cannot turn a failed gate into a pass.",
            ],
        )

    def start(self):
        binary = self.args.binary.resolve()
        base.require(binary.is_file(), f"Missing frozen HMENU executable: {binary}")
        base.require(base.sha(binary) == FROZEN_BINARY_SHA256,
                     "This runner requires the frozen p2-native-02 HMENU executable")
        original_child = base.OwnedChild

        def seeded_child(executable, directory, env=None, args=()):
            # The base has created out/data and written its own preferences here,
            # but has not launched a process. Keep the override local to start().
            base.require(base.sha(executable) == FROZEN_BINARY_SHA256,
                         "Frozen executable differs from the reviewed HMENU build")
            data = self.out / "data"
            path = data / "preferences.json"
            base.require(self.child is None and "fixture_preferences" not in self.report,
                         "Fixture preferences may only be seeded once, before the first primary")
            base.require(env is not None and Path(env["LYNE_DATA_DIR"]).resolve() == data.resolve(),
                         "Child data is not the fresh owned fixture directory")
            base.require(data.resolve().parent == self.out and path.resolve().parent == data.resolve(),
                         "Fixture preferences escaped the fresh output directory")
            before = json.loads(path.read_text(encoding="utf-8"))
            base.require(isinstance(before, dict), "Base preferences must be a JSON object")
            value = {**before, "close_action": "quit", "remember_close_choice": True}
            path.write_text(json.dumps(value, indent=2, ensure_ascii=False), encoding="utf-8")
            base.require(json.loads(path.read_text(encoding="utf-8")) == value,
                         "Prelaunch fixture preference write did not round trip")
            self.report["fixture_preferences"] = {
                "path": str(path), "before": before, "seeded": value,
                "sha256": base.sha(path), "written_before_process_start": True,
                "settings_write_or_persistence_acceptance": False,
                "qpc_ns": time.perf_counter_ns(),
            }
            for source in (Path(__file__), CLOSE_PATH):
                shutil.copy2(source, self.out / "runner-source" / source.name)
                base.require(base.sha(source) == base.sha(self.out / "runner-source" / source.name),
                             f"Runner source changed while freezing: {source.name}")
            self.save()
            return original_child(executable, directory, env=env, args=args)

        base.OwnedChild = seeded_child
        try:
            # Includes generated silence, own-foreground verification, physical
            # Ctrl down / Enter down-up / Ctrl up, and full-player capture.
            super().start()
        finally:
            base.OwnedChild = original_child
        self.report["full_player_entry"] = {
            "method": "Inherited Harness.start actual keybd_event Ctrl+Enter after activate_owned(fixture_startup)",
            "capture": "full-player-setup", "visibility_acceptance": "pending screenshot-bound parent review",
        }
        self.save()

    def review_full_player(self):
        self.stage = "full_player_review"
        self.geometry()
        self.capture_image(CAPTURE)
        capture = self.report["captures"][CAPTURE]
        path = self.out / f"{CAPTURE}.review.json"
        checkpoint = {
            "status": "waiting", "screenshot": capture["file"],
            "screenshot_sha256": capture["sha256"], "review_file": str(path),
            "timeout_seconds": self.args.review_timeout,
            "required_fields": ["screenshot_sha256", "reviewed", "reviewed_full_player_visible",
                                "reviewed_full_player_close", "points"],
            "required_points": ["full_player_close"],
            "coordinates": "Actual captured client pixels, 1280x800 at 96 DPI; no guesses",
        }
        self.report["visual_checkpoint"] = checkpoint
        self.save()
        print(json.dumps({"event": "review-actual-full-player-close", **checkpoint}, ensure_ascii=False), flush=True)

        def review_ready():
            self.own()
            return path.is_file()

        try:
            base.wait_for(review_ready, "screenshot-bound full-player X review", seconds=self.args.review_timeout)
            base.require(path.stat().st_size <= 16384, "Review exceeds 16 KiB")
            raw = path.read_bytes()
            value = json.loads(raw.decode("utf-8-sig"))
            base.require(isinstance(value, dict), "Review must be a JSON object")
            base.require(value.get("screenshot_sha256") == capture["sha256"],
                         "Review belongs to another screenshot")
            for field in ("reviewed", "reviewed_full_player_visible", "reviewed_full_player_close"):
                base.require(value.get(field) is True, f"Actual full-player prerequisite not confirmed: {field}")
            points = value.get("points")
            base.require(isinstance(points, dict) and set(points) == {"full_player_close"},
                         "Review must supply only the actual full_player_close center")
            point = points["full_player_close"]
            base.require(isinstance(point, list) and len(point) == 2 and all(type(n) is int for n in point),
                         "Full-player X requires two integer client coordinates")
            base.require(0 <= point[0] < 1280 and 0 <= point[1] < 800,
                         "Reviewed full-player X lies outside the captured client")
            base.require(base.sha(self.out / capture["file"]) == capture["sha256"],
                         "Screenshot changed during review")
            self.geometry()
            current = self.window.metadata()
            base.require(all(current[key] == capture["window"][key]
                             for key in ("hwnd", "window_rect", "client", "dpi")),
                         "Owned window geometry changed after the reviewed screenshot")
            checkpoint.update(status="reviewed", review=value,
                              review_sha256=base.hashlib.sha256(raw).hexdigest())
            self.report["full_player_entry"]["visibility_acceptance"] = "parent visually confirmed actual screenshot"
            self.save()
            return point
        except BaseException as error:
            checkpoint.update(status="rejected", error=f"{type(error).__name__}: {error}")
            self.save()
            raise

    def observe_normal_exit(self, evidence, label):
        evidence["pid"] = self.child.process.pid
        evidence["exit_code"] = self.child.process.wait(timeout=20)
        base.require(evidence["exit_code"] == 0, f"{label} did not exit 0")
        self.child.close()
        evidence["exit"] = dict(self.child.exit)
        base.require(evidence["exit"]["code"] == 0 and not evidence["exit"]["terminated_by_harness"],
                     f"{label} required force cleanup")
        evidence["owned_windows_after_exit"] = base.owned_windows(self.child.process.pid)
        base.require(not evidence["owned_windows_after_exit"], f"Owned windows survived {label}")
        base.wait_for(lambda: not self.icon_rect()["present"], f"{label} removes the owned tray icon")
        evidence["icon_after_exit"] = self.icon_rect()
        base.require(not evidence["icon_after_exit"]["present"], f"Owned tray icon survived {label}")
        self.completed_primaries.append({"label": label, "exit": dict(self.child.exit),
                                         "owned_windows": evidence["owned_windows_after_exit"],
                                         "icon": evidence["icon_after_exit"]})
        self.report["completed_primary_exits"] = list(self.completed_primaries)
        self.save()

    def full_player_quit(self, evidence):
        point = self.review_full_player()
        evidence["reviewed_close_point"] = point
        evidence["review_screenshot_sha256"] = self.report["captures"][CAPTURE]["sha256"]
        self.stage = "full_player_custom_close"
        self.click(*point, label="actual-reviewed-full-player-X-remembered-Quit")
        self.observe_normal_exit(evidence, "full-player X")

    def restart(self, evidence):
        self.stage = "same_data_new_primary"
        previous_pid = self.child.process.pid
        base.require(self.child.exit and self.child.exit["code"] == 0
                     and not self.child.exit["terminated_by_harness"], "Prior primary did not exit normally")
        base.require(len(self.completed_primaries) == 1, "Full-player exit gate is incomplete")
        self.endpoint.close()
        self.endpoint = None
        self.window = None
        probe = self.out / "probe-restarted"
        base.require(base.sha(self.binary) == FROZEN_BINARY_SHA256,
                     "Frozen executable changed before same-data restart")
        self.child = base.OwnedChild(self.binary, self.out / "child-restarted", env=self.env,
                                     args=("--native-probe", str(probe)))
        self.endpoint = base.EmbeddedEndpoint(self.child, probe)
        self.window = base.NativeWindow(self.child.process, width=1280, height=800)
        self.geometry()
        base.wait_for(lambda: self.icon_rect()["present"], "new primary registers its own tray icon")
        self.own()
        evidence.update(previous_pid=previous_pid, new_pid=self.child.process.pid,
                        data_directory=self.env["LYNE_DATA_DIR"], window=self.window.metadata(),
                        icon=self.icon_rect(), probe_ready=True,
                        lease_observation="Same-data new process remained alive as primary with its own probe, HWND and tray; not a second-instance handoff",
                        settings_write_or_persistence_acceptance=False)
        self.capture_image("02-same-data-new-primary")

    def tray_quit(self, evidence):
        self.stage = "restarted_tray_quit"
        evidence["menu"] = self.choose_menu("退出")
        self.observe_normal_exit(evidence, "restarted primary real HMENU tray Quit")

    def cleanup(self):
        self.report["last_acceptance_stage"] = self.stage
        self.report["cleanup_is_acceptance"] = False
        self.stage = "owned_cleanup"
        base.Harness.cleanup(self)
        checks = self.report["checks"]
        exits = [self.report.get("exit"), *self.report.get("secondary_exits", []),
                 *(item["exit"] for item in self.completed_primaries)]
        clean = all(item and item.get("code") == 0 and not item.get("terminated_by_harness") for item in exits)
        complete = [item["name"] for item in checks] == list(CHECKS) and all(item["passed"] for item in checks)
        passed = complete and len(self.completed_primaries) == 2 and clean and not self.report.get("cleanup_errors") and "fatal" not in self.report
        self.report.update(
            status="passed_full_player_close_checks" if passed else "failed_full_player_close_checks",
            expected_check_count=len(CHECKS), completed_check_count=len(checks),
            full_player_close_verified=any(item["name"] == CHECKS[0] and item["passed"] for item in checks),
            completed_primary_exits=list(self.completed_primaries),
            settings_write_or_persistence_acceptance=False,
            failure_interpretation=None if passed else "A failed runner gate is not automatically a product failure; inspect last_acceptance_stage and evidence. No subsequent acceptance actions ran.",
        )
        self.save()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=DEFAULT_BINARY)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--review-timeout", type=float, default=180)
    args = parser.parse_args()
    base.require(10 <= args.review_timeout <= 600, "Review timeout must be 10..600 seconds")
    base.dpi_aware()
    harness = FullPlayerCloseHarness(args)
    try:
        harness.start()
        for name, operation in zip(CHECKS, (harness.full_player_quit, harness.restart, harness.tray_quit)):
            if not harness.check(name, operation):
                break
    except BaseException as error:
        harness.report["fatal"] = f"{type(error).__name__}: {error}"
        harness.report["traceback"] = traceback.format_exc()
    finally:
        harness.cleanup()
    print(json.dumps({"status": harness.report["status"], "result": str(harness.out / "result.json")}, ensure_ascii=False), flush=True)
    return 0 if harness.report["status"] == "passed_full_player_close_checks" else 1


if __name__ == "__main__":
    raise SystemExit(main())
