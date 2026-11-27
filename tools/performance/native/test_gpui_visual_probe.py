import json
import unittest

from embedded import ApplicationError, validate_response
from gpui_visual_probe import (
    CATALOG,
    SOURCE_FILES,
    activate_scene,
    load_catalog,
    selected_scenarios,
)


class GpuiVisualProbeTests(unittest.TestCase):
    def test_scene_action_waits_until_navigation_has_reached_its_route(self):
        class DelayedEndpoint:
            def __init__(self):
                self.calls = []
                self.actions = []
                self.pending_route_checks = 0

            def request(self, path, body, timeout):
                self.assert_visual_request(path, body)
                action = body["action"]
                self.calls.append(action["kind"])
                self.actions.append(action)
                if action["kind"] == "navigate":
                    self.pending_route_checks = 1
                    return {}
                if action["kind"] == "inspect":
                    if self.pending_route_checks:
                        self.pending_route_checks -= 1
                        return {"route_matches": False}
                    return {"route_matches": True}
                return {}

            @staticmethod
            def assert_visual_request(path, body):
                if path != "/ui/visual" or "action" not in body:
                    raise AssertionError("unexpected visual probe request")

        endpoint = DelayedEndpoint()
        activate_scene(
            endpoint,
            None,
            {
                "operation": "navigate",
                "route": "search",
                "action": {
                    "kind": "search_results_fixture",
                    "artwork_titles": ["Fixture Result", "Other Result"],
                },
                "fixture_artwork": "matching_local_tracks",
            },
            tracks=[
                {"title": "Fixture Result", "media_id": "first-fixture-media-id"},
                {"title": "Other Result", "media_id": "second-fixture-media-id"},
            ],
        )

        self.assertEqual(
            endpoint.calls,
            ["navigate", "inspect", "inspect", "search_results_fixture"],
        )
        self.assertEqual(
            endpoint.actions[-1],
            {
                "kind": "search_results_fixture",
                "artwork_cache_keys": {
                    "Fixture Result": "first-fixture-media-id",
                    "Other Result": "second-fixture-media-id",
                },
            },
        )

    def test_source_manifest_covers_the_shared_and_settings_slider_drawers(self):
        sources = {path.as_posix() for path in SOURCE_FILES}
        self.assertTrue(
            {
                "apps/desktop-gpui/src/settings/slider.rs",
                "apps/desktop-gpui/src/value_slider.rs",
                "apps/desktop-gpui/src/value_slider/numeric.rs",
                "apps/desktop-gpui/src/value_slider/primitive.rs",
                "apps/desktop-gpui/src/value_slider/range_overlay.rs",
                "apps/desktop-gpui/src/search/results.rs",
                "apps/desktop-gpui/src/search/native_probe.rs",
                "crates/sumi-app/src/application/catalog/types.rs",
                "crates/sumi-app/src/application/ncm/native_operations.rs",
                "apps/desktop-gpui/scripts/visual-fixtures/night-journal.png",
                "apps/desktop-gpui/scripts/visual-fixtures/after-the-rain.png",
            }
            <= sources
        )

    def test_catalog_covers_all_native_routes_and_settings_categories(self):
        catalog = load_catalog(CATALOG)
        scenarios = catalog["scenarios"]
        routes = {item["route"] for item in scenarios if item.get("operation") == "navigate"}
        categories = {item["category"] for item in scenarios if item.get("operation") == "settings"}
        self.assertEqual(
            routes,
            {
                "home",
                "daily",
                "library",
                "artists",
                "albums",
                "folders",
                "statistics",
                "liked",
                "favorites",
                "cloud",
                "downloads",
                "recent",
                "search",
                "online_artist",
                "online_playlist",
            },
        )
        self.assertEqual(categories, set(range(11)) | {13})
        self.assertEqual(len(scenarios), 41)
        self.assertEqual(len(catalog["native_only"]), 7)
        self.assertTrue(all(item.get("reason") for item in scenarios if item.get("support") == "unsupported"))
        self.assertTrue({"settings-plugins", "settings-other"} <= {
            item["id"] for item in scenarios if item.get("support") == "unsupported"
        })
        reference_manifest_path = (
            CATALOG.parent.parent
            / "output"
            / "splayer-visual-final2-20261123"
            / "manifest.json"
        )
        reference_manifest = json.loads(reference_manifest_path.read_text(encoding="utf-8"))
        self.assertEqual(
            reference_manifest["catalog_sha256"],
            "aa9e1548c76585ae986af39ca66fc247c93ee3b50bb3e07ba602b8a8558f25c7",
        )

    def test_catalog_selection_preserves_requested_order(self):
        scenarios = load_catalog(CATALOG)
        selected = selected_scenarios(scenarios, ["history", "home"])
        self.assertEqual([item["id"] for item in selected], ["history", "home"])

    def test_catalog_selection_rejects_duplicate_and_unknown_ids(self):
        scenarios = load_catalog(CATALOG)
        with self.assertRaisesRegex(ValueError, "must not be repeated"):
            selected_scenarios(scenarios, ["home", "home"])
        with self.assertRaisesRegex(ValueError, "unknown scenario"):
            selected_scenarios(scenarios, ["missing"])

    def test_application_rejection_is_distinct_from_probe_protocol_failure(self):
        with self.assertRaisesRegex(ApplicationError, "fixture rejected"):
            validate_response({"id": 3, "error": "fixture rejected"}, 3)


if __name__ == "__main__":
    unittest.main()
