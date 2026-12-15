"""Keep measurement fixtures outside product implementation/API surfaces."""

from pathlib import Path
import re
import unittest

from gpui_visual_probe import SOURCE_FILES
from project_paths import ROOT


def _cfg_item_end(source: str, start: int) -> int:
    """Find the end of the Rust item or statement following a cfg attribute."""
    parens = brackets = braces = 0
    index = start
    while index < len(source):
        if source.startswith("//", index):
            newline = source.find("\n", index)
            index = len(source) if newline < 0 else newline + 1
            continue
        if source.startswith("/*", index):
            depth = 1
            index += 2
            while index < len(source) and depth:
                if source.startswith("/*", index):
                    depth += 1
                    index += 2
                elif source.startswith("*/", index):
                    depth -= 1
                    index += 2
                else:
                    index += 1
            continue
        if source[index] == '"':
            index += 1
            while index < len(source):
                if source[index] == "\\":
                    index += 2
                elif source[index] == '"':
                    index += 1
                    break
                else:
                    index += 1
            continue

        char = source[index]
        if char == "(":
            parens += 1
        elif char == ")":
            parens -= 1
        elif char == "[":
            brackets += 1
        elif char == "]":
            brackets -= 1
        elif char == "{":
            braces += 1
        elif char == "}":
            braces -= 1
            if braces == 0 and parens == 0 and brackets == 0:
                return index + 1
        elif char in ";," and parens == 0 and brackets == 0 and braces == 0:
            return index + 1
        index += 1
    return len(source)


def _strip_probe_and_test_items(source: str) -> str:
    cfg_attribute = re.compile(r"(?m)^[ \t]*#\[cfg\([^\]]*\)\][ \t]*")
    while True:
        match = next(
            (
                candidate
                for candidate in cfg_attribute.finditer(source)
                if "native-probe" in candidate.group()
                or re.search(r"cfg\(test\)", candidate.group())
            ),
            None,
        )
        if match is None:
            break
        item_start = match.end()
        while item_start < len(source) and source[item_start].isspace():
            item_start += 1
        item_end = _cfg_item_end(source, item_start)
        source = source[: match.start()] + source[item_end:]
    return source


class ProbeBoundaryTests(unittest.TestCase):
    def test_product_modules_limit_probe_code_to_gated_adapters(self):
        source = ROOT / "apps/desktop-gpui/src"
        composition = {"main.rs", "runtime.rs", "actions.rs", "render_probe.rs"}
        for path in source.rglob("*.rs"):
            relative = path.relative_to(source)
            if path.name in {"probe.rs", "native_probe.rs"} or "native_probe" in relative.parts:
                continue
            if relative.as_posix() in composition:
                continue
            with self.subTest(path=relative.as_posix()):
                product = _strip_probe_and_test_items(path.read_text(encoding="utf-8"))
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
