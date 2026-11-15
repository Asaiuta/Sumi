"""Prepared bounded settings/close-gesture UI runner. Do not execute on real user data.

F:/Python/python.exe -B <this-file> --binary <frozen-HMENU-binary> --out <fresh-output>

--close-surface=titlebar (default) retains the existing titlebar path.
--close-surface=full-player uses actual Ctrl+Enter and adds a reviewed close point.
One run, five shared bounded screenshot review checkpoints (default 180s each):
0. 00-main-before-settings -> 00-main-before-settings.review.json:
   {"screenshot_sha256":"...","reviewed":true,"points":{"settings":[x,y]}}
0a. 00a-quick-settings-menu -> 00a-quick-settings-menu.review.json:
   {"screenshot_sha256":"...","reviewed":true,"points":{"global_settings":[x,y]}}
1. 01-settings-initial -> 01-settings-initial.review.json:
   {"screenshot_sha256":"...","reviewed":true,"points":{"general":[x,y],"scroll":[x,y]},"wheel_delta":-480}
2. 02-system-close-rows -> 02-system-close-rows.review.json:
   {"screenshot_sha256":"...","reviewed":true,"default_hide_off":true,
    "points":{"close_action":[x,y],"remember":[x,y],"dismiss":[x,y]}}
3. 03-close-options -> 03-close-options.review.json:
   {"screenshot_sha256":"...","reviewed":true,"points":{"quit_option":[x,y]}}

Full-player mode adds this checkpoint immediately before custom X:
4. 09-before-custom-full-player-Quit -> 09-before-custom-full-player-Quit.review.json:
   {"screenshot_sha256":"...","reviewed":true,"points":{"full_player_close":[x,y]}}
   Confirm the actual full player is visible; reject review if Ctrl+Enter failed.

Use actual Lyne screenshot coordinates, never source-derived guesses. Checkpoint0
identifies the main-window settings gear; checkpoint0a identifies the actual
Global Settings menu row; checkpoint1 identifies General and a safe scroll region.
Both initial and restarted navigation use gear -> Global Settings -> General.
The same reviewed coordinates are reused after restart at the verified client size.
Empty/wrong/missing review fails the run and invokes existing owned cleanup.
No UIA, CDP or probe close actions. Known R7 Ctrl+, remains outside this bounded run.
Only the selected custom-close surface is exercised; prior evidence is not rewritten.
"""
import argparse
import importlib.util
import json
from pathlib import Path
import shutil
import sys
import time
import traceback

import win32api
import win32con
import win32gui
import win32process

CLOSE_PATH = Path(__file__).with_name("p2-close-ui.py")
spec = importlib.util.spec_from_file_location("p2_close_ui", CLOSE_PATH)
close_ui = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = close_ui
spec.loader.exec_module(close_ui)
base = close_ui.base
CHECKS = (
    "reviewed_settings_rows_write_quit_and_remember",
    "alt_f4_hides_despite_remembered_quit",
    "sc_close_hides_despite_remembered_quit",
    "custom_titlebar_x_quits",
    "same_data_restart_persists_and_normal_tray_quits",
)


class SettingsCloseHarness(close_ui.CloseUiHarness):
    def __init__(self, args):
        super().__init__(args)
        self.completed_primaries = []
        self.settings_points = None
        self.settings_gear = None
        self.global_settings = None
        self.navigation = self.saved_settings = None
        self.expected_checks = tuple(
            "custom_full_player_x_quits"
            if name == "custom_titlebar_x_quits" and args.close_surface == "full-player" else name
            for name in CHECKS
        )
        self.report["close_policy_contract"] = "Current delegated requirement: Alt+F4 and SC_CLOSE hide regardless of remembered Quit; the selected custom X follows remembered Quit. Older PRD same-policy wording is not the oracle for this run."
        self.report.update(scope="Actual settings preference input and system/custom close policies; same-data primary restart",
                           close_surface=args.close_surface,
                           expected_checks=list(self.expected_checks), runner_sha256=base.sha(__file__),
                           imported_close_runner_sha256=base.sha(CLOSE_PATH),
                           limitations=[
                               "Five shared screenshot-bound reviews supply settings coordinates; full-player mode adds its actual close-control review.",
                               "Known R7 Ctrl+, did not open settings in the previous trial; this runner uses the reviewed gear and does not validate or modify shortcuts.",
                               "Alt+F4 uses real keys; SC_CLOSE is directed to the verified owned main HWND.",
                               "Tray cleanup uses the existing real HMENU/production tray callback, not physical icon hit testing.",
                               "Frozen executable identity is recorded; current checkout equivalence is not inferred.",
                               f"Only the {args.close_surface} custom X is exercised by this run; other-surface evidence remains independent.",
                               "Silent audio setup and rejecting proxy are inherited; no acoustic acceptance is claimed.",
                           ])

    def chord(self, modifiers, key, label):
        hwnd = self.foreground()
        pressed = []
        try:
            for modifier in modifiers:
                win32api.keybd_event(modifier, 0, 0, 0)
                pressed.append(modifier)
            base.require(win32gui.GetForegroundWindow() == hwnd, "Foreground changed before keyboard gesture")
            win32api.keybd_event(key, 0, 0, 0)
            pressed.append(key)
            time.sleep(.04)
        finally:
            for value in reversed(pressed):
                win32api.keybd_event(value, 0, win32con.KEYEVENTF_KEYUP, 0)
        self.report.setdefault("keyboard_gestures", []).append({"label":label,"hwnd":hwnd,
                         "pid":self.child.process.pid,"modifiers":modifiers,"key":key,
                         "qpc_ns":time.perf_counter_ns()})
        self.save()
        time.sleep(.4)

    def review(self, name, keys, extra=()):
        self.capture_image(name)
        digest = self.report["captures"][name]["sha256"]
        path = self.out / (name + ".review.json")
        checkpoint = {"status":"waiting","capture":name + ".png","sha256":digest,
                      "review_file":str(path),"required_points":list(keys),"required_fields":list(extra)}
        self.report.setdefault("reviews", {})[name] = checkpoint
        self.save()
        print(json.dumps({"event":"review-actual-settings",**checkpoint},ensure_ascii=False),flush=True)
        base.wait_for(path.is_file, "actual settings screenshot review", seconds=self.args.review_timeout)
        value = json.loads(path.read_text(encoding="utf-8-sig"))
        base.require(value.get("reviewed") is True and value.get("screenshot_sha256") == digest,
                     "Settings review is not bound to the actual screenshot")
        points = value.get("points", {})
        base.require(set(points) == set(keys), "Unexpected or missing settings coordinates")
        for key, point in points.items():
            base.require(isinstance(point,list) and len(point)==2 and all(type(n) is int for n in point),f"Invalid {key} point")
            base.require(0 <= point[0] < 1280 and 0 <= point[1] < 800,f"{key} outside reviewed client")
        for key in extra:
            base.require(key in value,f"Missing review field {key}")
        checkpoint.update(status="reviewed",value=value,review_sha256=base.sha(path))
        self.save()
        return value

    def wheel(self, point, delta):
        hwnd = self.foreground()
        base.require(type(delta) is int and -2400 <= delta <= 0,"Settings wheel must be bounded downward/zero")
        screen = win32gui.ClientToScreen(hwnd,tuple(point))
        win32api.SetCursorPos(screen)
        hit = win32gui.WindowFromPoint(screen)
        base.require(win32process.GetWindowThreadProcessId(hit)[1] == self.child.process.pid,"Scroll region is occluded by another process")
        if delta:
            win32api.mouse_event(win32con.MOUSEEVENTF_WHEEL,0,0,delta,0)
            time.sleep(.65)
        self.move_away()

    def persist_expected(self, name, close="quit", remember=True):
        def ready():
            item = self.preferences(name + "-poll")
            return item["close_action"]==close and item["remember_close_choice"]==remember and item["explicit_close_action"] and item["explicit_remember_close_choice"]
        base.wait_for(ready,"settings preference write",seconds=5)
        return self.require_preferences(name,close=close,remember=remember,explicit=True)

    def settings(self, evidence):
        self.require_preferences("settings-initial-defaults")
        entry = self.review("00-main-before-settings",("settings",))
        self.settings_gear = entry["points"]["settings"]
        self.click(*self.settings_gear,label="actual-reviewed-settings-gear")
        quick_menu = self.review("00a-quick-settings-menu",("global_settings",))
        self.global_settings = quick_menu["points"]["global_settings"]
        self.click(*self.global_settings,label="actual-reviewed-global-settings-menu-row")
        navigation = self.review("01-settings-initial",("general","scroll"),("wheel_delta",))
        self.navigation = navigation
        self.click(*navigation["points"]["general"],label="actual-General-category")
        self.wheel(navigation["points"]["scroll"],navigation["wheel_delta"])
        rows = self.review("02-system-close-rows",("close_action","remember","dismiss"),("default_hide_off",))
        base.require(rows["default_hide_off"] is True,"Actual settings default Hide/off was not confirmed")
        self.settings_points = rows["points"]
        self.click(*self.settings_points["close_action"],label="actual-close-action-select")
        choices = self.review("03-close-options",("quit_option",))
        self.click(*choices["points"]["quit_option"],label="actual-settings-Quit-option")
        evidence["after_select"] = self.persist_expected("settings-Quit-before-remember",remember=False)
        self.capture_image("04-settings-quit-selected")
        self.click(*self.settings_points["remember"],label="actual-remember-close-switch")
        evidence["after_remember"] = self.persist_expected("settings-Quit-remember-on")
        self.saved_settings = self.capture_image("05-settings-quit-and-remember")
        self.click(*self.settings_points["dismiss"],label="actual-settings-dismiss")
        self.capture_image("06-main-after-settings")

    def alt_f4(self, evidence):
        self.require_preferences("before-alt-f4",close="quit",remember=True,explicit=True)
        self.chord([win32con.VK_MENU],win32con.VK_F4,"actual-Alt-F4")
        evidence["hidden"] = self.observe_hidden("Alt+F4 hides despite Quit preference")
        evidence["preferences"] = self.require_preferences("after-alt-f4",close="quit",remember=True,explicit=True)
        self.restore_second(evidence)
        self.capture_image("07-alt-f4-restored")

    def sc_close(self, evidence):
        hwnd = self.foreground()
        win32gui.PostMessage(hwnd,win32con.WM_SYSCOMMAND,win32con.SC_CLOSE,0)
        evidence["message"] = {"hwnd":hwnd,"pid":self.child.process.pid,"message":"WM_SYSCOMMAND","wparam":"SC_CLOSE"}
        evidence["hidden"] = self.observe_hidden("SC_CLOSE hides despite Quit preference")
        evidence["preferences"] = self.require_preferences("after-sc-close",close="quit",remember=True,explicit=True)
        self.restore_second(evidence)
        self.capture_image("08-sc-close-restored")

    def custom_quit(self, evidence):
        self.require_preferences("before-custom-Quit",close="quit",remember=True,explicit=True)
        evidence["close_surface"] = self.args.close_surface
        if self.args.close_surface == "full-player":
            evidence["entry_shortcut"] = {
                "keys": "Ctrl+Enter",
                "binding_source": "apps/desktop-gpui/src/shortcuts.rs: OpenPlayer default enter with control=true",
                "prior_runtime_capture": "p2-settings-close-ui-05/full-player-setup.png",
                "prior_runtime_capture_sha256": "7e41f23029d725a97d4c85e3e0780bc9cc8484ba054ab359a68e3743ce68a359",
            }
            self.chord([win32con.VK_CONTROL],win32con.VK_RETURN,"actual-open-full-player-Ctrl-Enter")
            reviewed = self.review("09-before-custom-full-player-Quit",("full_player_close",))
            evidence["reviewed_close_point"] = reviewed["points"]["full_player_close"]
            self.click(*evidence["reviewed_close_point"],label="actual-full-player-X-remembered-Quit")
        else:
            self.capture_image("09-before-custom-titlebar-Quit")
            self.click(1248,32,label="actual-main-titlebar-X-remembered-Quit")
        base.require(self.child.process.wait(timeout=20)==0,"Remembered custom X did not exit0")
        evidence["pid"] = self.child.process.pid
        evidence["windows"] = base.owned_windows(self.child.process.pid)
        base.require(not evidence["windows"],"Owned windows remain after custom Quit")
        self.child.close()
        evidence["exit"] = self.child.exit
        base.require(evidence["exit"]["code"]==0 and not evidence["exit"]["terminated_by_harness"],"Custom Quit required forced cleanup")
        self.completed_primaries.append(dict(pid=evidence["pid"],exit=evidence["exit"]))
        self.report["completed_primary_exits"] = list(self.completed_primaries)

    def restart(self, evidence):
        old_pid = self.child.process.pid
        base.require(self.child.process.poll()==0,"Previous primary did not release its lifetime")
        self.endpoint.close()
        self.endpoint = None
        # Same frozen executable, environment and data; new child/probe evidence paths only.
        self.child = base.OwnedChild(self.binary,self.out/"child-restarted",env=self.env,
                                    args=("--native-probe",str(self.out/"probe-restarted")))
        self.window = None
        self.endpoint = base.EmbeddedEndpoint(self.child,self.out/"probe-restarted")
        self.window = base.NativeWindow(self.child.process,width=1280,height=800)
        self.geometry()
        base.require(self.child.process.pid != old_pid,"Primary restart reused the earlier live identity")
        base.wait_for(lambda:self.icon_rect()["present"],"restarted primary owns its tray icon")
        time.sleep(.5)
        self.own()
        evidence.update(previous_pid=old_pid,new_pid=self.child.process.pid,data_directory=self.env["LYNE_DATA_DIR"],
                        new_window=self.window.metadata(),new_icon=self.icon_rect())
        evidence["persisted"] = self.require_preferences("after-same-data-primary-restart",close="quit",remember=True,explicit=True)
        self.capture_image("10-same-data-primary-restarted")
        evidence["lease_observation"] = "New primary stayed alive with its own main HWND and tray after prior primary exited; second-instance handoff did not consume it."
        self.click(*self.settings_gear,label="restarted-primary-reviewed-settings-gear")
        self.click(*self.global_settings,label="restarted-primary-reviewed-global-settings-menu-row")
        self.click(*self.navigation["points"]["general"],label="restarted-General-category")
        self.wheel(self.navigation["points"]["scroll"],self.navigation["wheel_delta"])
        restored = self.capture_image("11-restarted-settings-quit-and-remember")
        deltas = {}
        for name,half_width,half_height in (("close_action",80,12),("remember",18,10)):
            x,y = self.settings_points[name]
            box = (x-half_width,y-half_height,x+half_width,y+half_height)
            base.require(0 <= box[0] < box[2] <= 1280 and 0 <= box[1] < box[3] <= 800,"Settings comparison patch outside client")
            deltas[name] = close_ui.mean_difference(self.saved_settings.crop(box),restored.crop(box))
            base.require(deltas[name] <= 3,f"Restarted settings {name} pixels differ from actual Quit/on baseline: {deltas[name]:.3f}")
        evidence["loaded_settings_pixel_differences"] = deltas
        self.click(*self.settings_points["dismiss"],label="restarted-settings-dismiss")
        evidence["menu"] = self.choose_menu("退出")
        base.require(self.child.process.wait(timeout=20)==0,"Restarted primary real tray Quit failed")
        base.require(not base.owned_windows(self.child.process.pid),"Restarted primary windows survived normal Quit")

    def cleanup(self):
        super().cleanup()
        checks = self.report["checks"]
        exits = [self.report.get("exit"),*self.report.get("secondary_exits",[]),
                 *(value["exit"] for value in self.completed_primaries)]
        clean = bool(exits) and all(value and value.get("code")==0 and not value.get("terminated_by_harness") for value in exits)
        passed = [value["name"] for value in checks]==list(self.expected_checks) and all(value["passed"] for value in checks)
        surface_verified = any(value["name"] == self.expected_checks[3] and value["passed"] for value in checks)
        self.report.update(status="passed_settings_close_checks" if passed and clean and not self.report.get("cleanup_errors") and "fatal" not in self.report else "failed_settings_close_checks",
                           expected_check_count=len(self.expected_checks),completed_check_count=len(checks),
                           close_surface=self.args.close_surface,close_surface_verified=surface_verified,
                           completed_primary_exits=list(self.completed_primaries),
                           still_open=(["full-player separate X"] if self.args.close_surface == "titlebar" else
                                       ([] if surface_verified else ["full-player separate X"])) + ["R7 real Ctrl+, settings shortcut"])
        self.save()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",type=Path,required=True)
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--review-timeout",type=float,default=180)
    parser.add_argument("--close-surface",choices=("titlebar","full-player"),default="titlebar")
    args=parser.parse_args()
    base.require(10<=args.review_timeout<=600,"Review timeout must be10..600 seconds")
    base.dpi_aware()
    harness=SettingsCloseHarness(args)
    try:
        harness.start()
        for source in (Path(__file__),CLOSE_PATH):
            shutil.copy2(source,harness.out/"runner-source"/source.name)
        harness.foreground()
        harness.key(win32con.VK_ESCAPE)
        time.sleep(.35)
        for name,operation in zip(harness.expected_checks,(harness.settings,harness.alt_f4,harness.sc_close,harness.custom_quit,harness.restart)):
            if not harness.check(name,operation):
                break
    except BaseException as error:
        harness.report["fatal"]=f"{type(error).__name__}: {error}"
        harness.report["traceback"]=traceback.format_exc()
    finally:
        harness.cleanup()
    print(json.dumps({"status":harness.report["status"],"close_surface":harness.args.close_surface,"result":str(harness.out/"result.json")},ensure_ascii=False),flush=True)
    return 0 if harness.report["status"]=="passed_settings_close_checks" else 1


if __name__=="__main__":
    raise SystemExit(main())
