"""Keep measurement fixtures outside product implementation/API surfaces."""

from pathlib import Path
import re
import unittest

from gpui_visual_probe import SOURCE_FILES
from project_paths import ROOT


class ProbeBoundaryTests(unittest.TestCase):
    def test_product_modules_only_declare_gated_probe_adapters(self):
        source = ROOT / "apps/desktop-gpui/src"
        composition = {"main.rs", "runtime.rs", "actions.rs", "render_probe.rs"}
        declaration = re.compile(
            r'#\[cfg\(all\(windows, feature = "native-probe"\)\)\]\s*'
            r'pub\((?:crate|in crate::\w+)\) mod probe;'
        )
        for path in source.rglob("*.rs"):
            relative = path.relative_to(source)
            if path.name in {"probe.rs", "native_probe.rs"} or "native_probe" in relative.parts:
                continue
            if relative.as_posix() in composition:
                continue
            with self.subTest(path=relative.as_posix()):
                product = declaration.sub("", path.read_text(encoding="utf-8"))
                self.assertNotIn('feature = "native-probe"', product)
                self.assertNotIn("native_probe::", product)
                self.assertNotIn("probe_content!", product)
                # Hotkey conflict probing is a real product feature.
                self.assertNotRegex(product, r"\bfn probe_(?!hotkey\b)\w+")

    def test_platform_has_no_acceptance_environment_branch(self):
        source = ROOT / "apps/desktop-gpui/src/platform"
        for path in source.rglob("*.rs"):
            with self.subTest(path=path.name):
                self.assertNotIn("CODEX_ACCEPTANCE_DESKTOP", path.read_text(encoding="utf-8"))

    def test_manifest_includes_nested_probe_adapters_and_transport(self):
        sources = {path.as_posix() for path in SOURCE_FILES}
        for relative in (
            "native_probe/arguments.rs",
            "native_probe/commands.rs",
            "native_probe/fixtures.rs",
            "service_adapter/probe.rs",
            "cloud/upload/probe.rs",
            "downloads/view/probe.rs",
            "settings/cache/probe.rs",
            "shell/probe.rs",
        ):
            self.assertIn((Path("apps/desktop-gpui/src") / relative).as_posix(), sources)
        self.assertEqual(len(SOURCE_FILES), len(sources))
