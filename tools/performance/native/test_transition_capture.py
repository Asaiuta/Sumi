from pathlib import Path
import json
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image

import transition_capture as capture


class Endpoint:
    def __init__(
        self,
        *,
        final_player_state=None,
        pending_route_checks=0,
        motion_preferences=None,
        route_motion=None,
        shared_cover=None,
        player_shared_cover=None,
        player_shared_cover_active=False,
        full_player_motion=None,
    ):
        self.calls = []
        self.inspect_count = 0
        self.full_player = False
        self.final_player_state = final_player_state
        self.pending_route_checks = pending_route_checks
        self.motion_preferences = motion_preferences or {}
        self.route_motion = route_motion
        self.shared_cover = shared_cover
        self.player_shared_cover = player_shared_cover
        self.player_shared_cover_active = player_shared_cover_active
        self.full_player_motion = full_player_motion

    def command(self, operation, body=None, timeout=5):
        action = body["action"]
        self.calls.append(action)
        if action["kind"] == "full_player":
            self.full_player = action["open"]
        if action["kind"] != "inspect":
            return {}
        route_motion = self.route_motion
        if callable(route_motion):
            route_motion = route_motion(self.inspect_count)
        shared_cover = self.shared_cover
        if callable(shared_cover):
            shared_cover = shared_cover(self.inspect_count)
        player_shared_cover = self.player_shared_cover
        if callable(player_shared_cover):
            player_shared_cover = player_shared_cover(self.inspect_count)
        full_player_motion = self.full_player_motion
        if callable(full_player_motion):
            full_player_motion = full_player_motion(self.inspect_count)
        self.inspect_count += 1
        route_matches = self.pending_route_checks == 0
        self.pending_route_checks = max(0, self.pending_route_checks - 1)
        return {
            "route_matches": route_matches,
            "route": action.get("route"),
            "content": "populated",
            "full_player": self.full_player if self.final_player_state is None else self.final_player_state,
            "motion_preferences": self.motion_preferences,
            "route_motion": route_motion,
            "shared_cover": shared_cover,
            "player_shared_cover": player_shared_cover,
            "player_shared_cover_active": self.player_shared_cover_active,
            "full_player_motion": full_player_motion,
        }


class Window:
    def __init__(self):
        self.index = 0

    def capture(self):
        self.index += 1
        stamp = capture.time.perf_counter_ns()
        image = Image.new("RGB", (32, 32), (self.index * 17 % 255, 20, 40))
        return image, stamp, capture.time.perf_counter_ns()


class TransitionCaptureTests(unittest.TestCase):
    def setUp(self):
        capture.OUTPUT_ROOT.mkdir(exist_ok=True)
        self.directory = tempfile.TemporaryDirectory(
            dir=capture.OUTPUT_ROOT, prefix="transition-capture-test-"
        )
        self.addCleanup(self.directory.cleanup)
        self.output = Path(self.directory.name)
        self.images = self.output / "frames"
        self.images.mkdir()
        self.manifest = {"phases": []}

    def run_sequence(self, endpoint, **kwargs):
        with patch.object(capture, "sleep_until"):
            return capture.capture_transition(
                endpoint,
                Window(),
                phase="fixture",
                target_route="fixture_album",
                output_dir=self.images,
                before_image=Image.new("RGB", (32, 32)),
                manifest=self.manifest,
                manifest_path=self.output / "manifest.json",
                **kwargs,
            )

    def test_route_sequence_keeps_transitioning_states_and_all_sample_artifacts(self):
        endpoint = Endpoint(pending_route_checks=1)
        result = self.run_sequence(endpoint)
        self.assertEqual(result["status"], "captured")
        self.assertEqual(
            [frame["requested_offset_ms_from_action_ack"] for frame in result["frames"]],
            list(capture.SAMPLE_OFFSETS_MS),
        )
        self.assertFalse(result["frames"][0]["route_inspect"]["route_matches"])
        self.assertTrue(result["frames"][-1]["route_inspect"]["state_matches"])
        for frame in result["frames"]:
            self.assertTrue((capture.ROOT / frame["screenshot"]).is_file())
            self.assertEqual(len(frame["sha256"]), 64)
            self.assertIn("capture_requested_utc", frame)
            self.assertIn("capture_requested_monotonic_ns", frame)
        saved = json.loads((self.output / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(saved["phases"][0]["status"], "captured")

    def test_player_sequence_dispatches_full_player_and_covers_surface_duration(self):
        endpoint = Endpoint()
        endpoint.motion_preferences = capture.expected_motion_preferences(
            {
                "seamless_transition": True,
                "route_transition": "zoom",
                "reduce_motion": False,
                "player_layout": "classic",
            }
        )
        endpoint.player_shared_cover = lambda index: {
            "elapsed_ms": index * 50,
            "moving": index * 50 < 360,
            "waiting_for_target": False,
        }
        endpoint.full_player_motion = lambda index: {
            "phase": "Entering" if index < 10 else "Present",
            "progress": min(index * 0.1, 1.0),
            "elapsed_ms": index * 50,
            "moving": index < 10,
        }
        result = self.run_sequence(
            endpoint,
            action={"kind": "full_player", "open": True},
            expected_full_player=True,
            expected_full_player_motion_duration_ms=500,
            sample_offsets_ms=capture.PLAYER_SAMPLE_OFFSETS_MS,
            expected_motion_settings=endpoint.motion_preferences,
            player_shared_cover_active_duration_ms=360,
        )
        self.assertEqual(endpoint.calls[0], {"kind": "full_player", "open": True})
        self.assertEqual(result["requested_offsets_ms"][-1], 550)
        self.assertTrue(result["frames"][-1]["route_inspect"]["state_matches"])

    def test_no_shared_motion_requires_zoom_only_reduced_and_disabled_states(self):
        cases = (
            (
                {"seamless_transition": False, "route_transition": "zoom", "reduce_motion": False},
                lambda index: {
                    "scale": 0.97 if index < 5 else 1.0,
                    "opacity": 0.1 if index < 5 else 1.0,
                    "offset": 0.0,
                    "elapsed_ms": index * 35,
                    "moving": index < 5,
                },
                {"duration_ms": 150, "active_range": (0.969, 1.001)},
                0.97,
            ),
            (
                {"seamless_transition": True, "route_transition": "zoom", "reduce_motion": True},
                None,
                {"duration_ms": 0, "active_range": (1.0, 1.0)},
                1.0,
            ),
            (
                {"seamless_transition": False, "route_transition": "none", "reduce_motion": False},
                None,
                {"duration_ms": 0, "active_range": (1.0, 1.0)},
                1.0,
            ),
        )
        for settings, route_motion, route_scale, expected_scale in cases:
            with self.subTest(settings=settings):
                preferences = capture.expected_motion_preferences(settings)
                endpoint = Endpoint(motion_preferences=preferences, route_motion=route_motion)
                self.manifest = {"phases": []}
                result = self.run_sequence(
                    endpoint,
                    expected_motion_settings=preferences,
                    shared_cover_active_duration_ms=0,
                    expected_route_scale=route_scale,
                )
                self.assertTrue(all(not frame["route_inspect"]["shared_cover"] for frame in result["frames"]))
                route_scales = [frame["route_inspect"]["route_scale"] for frame in result["frames"]]
                self.assertTrue(all(scale in {expected_scale, 1.0} for scale in route_scales))
                self.assertIn(expected_scale, route_scales)

    def test_bad_route_scale_marks_each_affected_frame_and_preserves_the_manifest(self):
        settings = {
            "seamless_transition": False,
            "route_transition": "zoom",
            "reduce_motion": False,
        }
        preferences = capture.expected_motion_preferences(settings)
        endpoint = Endpoint(
            motion_preferences=preferences,
            route_motion={
                "scale": 1.2,
                "opacity": 0.1,
                "offset": 0.0,
                "elapsed_ms": 20,
                "moving": True,
            },
        )
        with self.assertRaisesRegex(RuntimeError, "motion state"):
            self.run_sequence(
                endpoint,
                expected_motion_settings=preferences,
                expected_route_scale={"duration_ms": 150, "active_range": (0.969, 1.001)},
            )
        saved = json.loads((self.output / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(saved["phases"][0]["status"], "failed")
        self.assertEqual(len(saved["phases"][0]["state_mismatch_offsets_ms"]), len(capture.SAMPLE_OFFSETS_MS))

    def test_route_scale_uses_gpui_elapsed_time_when_action_ack_is_late(self):
        endpoint = Endpoint(
            route_motion=lambda index: {
                "scale": 0.99 if index == 0 else 1.0,
                "opacity": 1.0,
                "offset": 0.0,
                "elapsed_ms": 120 if index == 0 else 160,
                "moving": index == 0,
            }
        )

        result = self.run_sequence(
            endpoint,
            sample_offsets_ms=(0, 35),
            expected_route_scale={"duration_ms": 150, "active_range": (0.969, 1.001)},
        )

        self.assertEqual(result["status"], "captured")
        self.assertTrue(result["frames"][0]["route_inspect"]["state_matches"])
        self.assertTrue(result["frames"][1]["route_inspect"]["state_matches"])

    def test_shared_cover_uses_sampled_elapsed_and_extends_after_target_wait(self):
        endpoint = Endpoint(
            shared_cover=lambda index: (
                {
                    "elapsed_ms": None,
                    "moving": False,
                    "waiting_for_target": True,
                    "phase": "waiting_for_target",
                }
                if index < len(capture.SAMPLE_OFFSETS_MS)
                else {
                    "elapsed_ms": (index - len(capture.SAMPLE_OFFSETS_MS)) * 35,
                    "moving": (index - len(capture.SAMPLE_OFFSETS_MS)) * 35 < 260,
                    "waiting_for_target": False,
                }
            )
        )

        result = self.run_sequence(endpoint, shared_cover_active_duration_ms=260)

        self.assertEqual(result["status"], "captured")
        self.assertGreater(len(result["frames"]), len(capture.SAMPLE_OFFSETS_MS))
        self.assertTrue(result["frames"][0]["route_inspect"]["state_matches"])
        self.assertTrue(
            any(frame["route_inspect"]["shared_cover"]["waiting_for_target"] for frame in result["frames"])
        )
        self.assertTrue(any(frame["route_inspect"]["shared_cover"]["moving"] for frame in result["frames"]))
        self.assertFalse(result["frames"][-1]["route_inspect"]["shared_cover"]["moving"])

    def test_shared_cover_deadline_uses_gpui_elapsed_after_late_action_ack(self):
        endpoint = Endpoint(
            shared_cover=lambda index: {
                "elapsed_ms": 30 if index == 0 else 273,
                "moving": index == 0,
                "waiting_for_target": False,
            }
        )

        result = self.run_sequence(
            endpoint,
            sample_offsets_ms=(0, 210),
            shared_cover_active_duration_ms=260,
        )

        self.assertEqual(result["status"], "captured")
        self.assertTrue(result["frames"][0]["route_inspect"]["state_matches"])
        self.assertTrue(result["frames"][1]["route_inspect"]["state_matches"])
        self.assertFalse(result["frames"][1]["route_inspect"]["shared_cover"]["moving"])

    def test_shared_cover_completion_remains_verifiable_after_shell_cleanup(self):
        endpoint = Endpoint(
            route_motion=lambda index: {
                "scale": 1.0,
                "opacity": 1.0,
                "offset": 0.0,
                "elapsed_ms": 245 if index == 0 else 280,
                "moving": False,
                "leaving": False,
            },
            shared_cover=lambda index: (
                {
                    "elapsed_ms": 239,
                    "target_wait_elapsed_ms": 6,
                    "moving": True,
                    "waiting_for_target": False,
                    "phase": "moving",
                }
                if index == 0
                else None
            ),
        )

        result = self.run_sequence(
            endpoint,
            sample_offsets_ms=(0, 35),
            shared_cover_active_duration_ms=260,
        )

        self.assertEqual(result["status"], "captured")
        self.assertTrue(result["frames"][1]["route_inspect"]["state_matches"])
        self.assertGreaterEqual(
            result["frames"][1]["route_inspect"]["shared_cover_elapsed_from_route_ms"], 260
        )

    def test_player_shared_cover_completion_uses_presence_clock_after_cleanup(self):
        endpoint = Endpoint(
            player_shared_cover=lambda index: (
                {
                    "elapsed_ms": 320,
                    "target_wait_elapsed_ms": 180,
                    "moving": True,
                    "waiting_for_target": False,
                    "phase": "moving",
                }
                if index == 0
                else None
            ),
            full_player_motion=lambda index: {
                "phase": "Entering",
                "progress": 0.9,
                "elapsed_ms": 500 if index == 0 else 570,
                "moving": True,
            },
        )

        result = self.run_sequence(
            endpoint,
            sample_offsets_ms=(0, 35),
            player_shared_cover_active_duration_ms=360,
        )

        self.assertEqual(result["status"], "captured")
        self.assertTrue(result["frames"][1]["route_inspect"]["state_matches"])
        self.assertGreaterEqual(
            result["frames"][1]["route_inspect"]["player_shared_cover_elapsed_from_presence_ms"], 360
        )

    def test_route_zoom_uses_observed_leaving_direction_and_duration(self):
        endpoint = Endpoint(
            route_motion=lambda index: {
                "scale": 1.01 if index == 0 else 1.02 if index == 1 else 0.98 if index == 2 else 1.0,
                "opacity": 0.9 if index == 0 else 0.0 if index == 1 else 0.8 if index == 2 else 1.0,
                "offset": 0.0,
                "elapsed_ms": 55 if index in {0, 2} else 110 if index == 1 else 160,
                "moving": index in {0, 2},
                "leaving": index in {0, 1},
            }
        )

        result = self.run_sequence(
            endpoint,
            sample_offsets_ms=(0, 35, 70, 105),
            expected_route_scale={
                "leaving_duration_ms": 100,
                "entering_duration_ms": 150,
                "leaving_active_range": (1.0, 1.021),
                "entering_active_range": (0.969, 1.001),
            },
        )

        self.assertEqual(result["status"], "captured")
        self.assertTrue(all(frame["route_inspect"]["state_matches"] for frame in result["frames"]))

    def test_incomplete_final_player_state_keeps_failed_manifest_and_frames(self):
        with self.assertRaisesRegex(RuntimeError, "motion state"):
            self.run_sequence(
                Endpoint(final_player_state=False),
                action={"kind": "full_player", "open": True},
                expected_full_player=True,
            )
        saved = json.loads((self.output / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(saved["phases"][0]["status"], "failed")
        self.assertEqual(len(saved["phases"][0]["frames"]), len(capture.SAMPLE_OFFSETS_MS))

    def test_default_matrix_covers_routes_and_both_player_layouts_with_motion_switches(self):
        self.assertEqual(len(capture.SCENARIOS), 12)
        for mode in capture.MOTION_MODES:
            self.assertIn(f"route-{mode}", capture.SCENARIOS)
            self.assertIn(f"player-classic-{mode}", capture.SCENARIOS)
            self.assertIn(f"player-apple-{mode}", capture.SCENARIOS)
        self.assertFalse(capture.MOTION_MODES["zoom-only"]["seamless_transition"])
        self.assertTrue(capture.MOTION_MODES["reduced-motion"]["reduce_motion"])
        self.assertEqual(capture.MOTION_MODES["transitions-off"]["route_transition"], "none")
        self.assertEqual(
            capture.expected_motion_preferences(
                {"reduce_motion": True, "player_layout": "apple", "route_transition": "zoom"}
            ),
            {
                "reduce_motion_preference": True,
                "player_layout": "apple",
                "route_transition": "zoom",
            },
        )


if __name__ == "__main__":
    unittest.main()
