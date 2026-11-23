import unittest

from splayer_visual_probe import (
    ACCOUNTS,
    CATALOG,
    CONTRIBUTORS,
    WINDOW_VIEWPORTS,
    load_catalog,
)


class SplayerVisualProbeTests(unittest.TestCase):
    def test_catalog_covers_application_routes_settings_and_auxiliary_windows(self):
        catalog = load_catalog([])

        self.assertEqual(len(catalog), 41)
        self.assertEqual(sum(name.startswith("settings-") for name in catalog), 14)
        self.assertEqual(
            {scene["window"] for scene in catalog.values() if "window" in scene},
            {"desktop-lyric", "dynamic-island", "taskbar-lyric"},
        )
        self.assertEqual(
            WINDOW_VIEWPORTS,
            {
                "desktop-lyric": {"width": 800, "height": 200},
                "dynamic-island": {"width": 420, "height": 60},
                "taskbar-lyric": {"width": 480, "height": 56},
            },
        )
        self.assertIn("onboarding", catalog)
        self.assertIn("agreement-update", catalog)

    def test_every_applicable_account_has_visible_scene_content(self):
        catalog = load_catalog([])

        for name, scene in catalog.items():
            with self.subTest(scene=name):
                accounts = set(scene.get("accounts", ACCOUNTS))
                self.assertEqual(set(scene["ready"]), accounts)
                self.assertTrue(all(text.strip() for text in scene["ready"].values()))

        self.assertEqual(catalog["settings-general"]["ready"]["signed-out"], "语言")
        self.assertEqual(catalog["settings-about"]["ready"]["signed-in"], "检查更新")

    def test_about_page_sample_profiles_use_local_fixture_artwork(self):
        self.assertEqual(len(CONTRIBUTORS), 7)
        self.assertEqual(
            {item["avatar_url"] for item in CONTRIBUTORS},
            {"http://127.0.0.1:18765/__visual_probe/covers/avatar.svg"},
        )


if __name__ == "__main__":
    unittest.main()
