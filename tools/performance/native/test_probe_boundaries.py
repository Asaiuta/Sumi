"""Keep measurement fixtures outside product implementation/API surfaces."""

from pathlib import Path
import unittest

from gpui_visual_probe import SOURCE_FILES
from project_paths import ROOT


def _is_ident_start(char: str) -> bool:
    return char == "_" or char.isalpha()


def _is_ident_continue(char: str) -> bool:
    return char == "_" or char.isalnum()


def _preceded_by_ident(source: str, index: int) -> bool:
    return index > 0 and _is_ident_continue(source[index - 1])


def _starts_keyword(source: str, index: int, keyword: str) -> bool:
    end = index + len(keyword)
    return source.startswith(keyword, index) and (
        end == len(source) or not _is_ident_continue(source[end])
    )


def _skip_line_comment(source: str, index: int) -> int:
    newline = source.find("\n", index + 2)
    return len(source) if newline < 0 else newline + 1


def _skip_block_comment(source: str, index: int) -> int | None:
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
    return index if depth == 0 else None


def _skip_quoted_string(source: str, quote_index: int) -> int | None:
    index = quote_index + 1
    while index < len(source):
        char = source[index]
        if char == "\\":
            index += 2
        elif char == '"':
            return index + 1
        else:
            index += 1
    return None


def _raw_string_prefix(source: str, index: int) -> tuple[int, int] | None:
    if _preceded_by_ident(source, index):
        return None
    if source.startswith(("br", "cr"), index):
        cursor = index + 2
    elif source.startswith("r", index):
        cursor = index + 1
    else:
        return None
    hashes = 0
    while cursor < len(source) and source[cursor] == "#":
        hashes += 1
        cursor += 1
    if cursor < len(source) and source[cursor] == '"':
        return hashes, cursor
    return None


def _skip_raw_string(source: str, hashes: int, quote_index: int) -> int | None:
    closing = '"' + "#" * hashes
    end = source.find(closing, quote_index + 1)
    return None if end < 0 else end + len(closing)


def _skip_char_literal(source: str, quote_index: int) -> int | None:
    length = len(source)
    if quote_index + 1 >= length:
        return None
    nxt = source[quote_index + 1]
    if nxt == "\\":
        if quote_index + 2 >= length:
            return None
        esc = source[quote_index + 2]
        if esc == "x":
            close = quote_index + 5
        elif esc == "u" and quote_index + 3 < length and source[quote_index + 3] == "{":
            brace = source.find("}", quote_index + 4)
            if brace < 0:
                return None
            close = brace + 1
        else:
            close = quote_index + 3
        return close + 1 if close < length and source[close] == "'" else None
    if nxt != "'" and quote_index + 2 < length and source[quote_index + 2] == "'":
        return quote_index + 3
    return None


def _skip_comment_or_literal(source: str, index: int) -> tuple[bool, int | None]:
    if source.startswith("//", index):
        return True, _skip_line_comment(source, index)
    if source.startswith("/*", index):
        return True, _skip_block_comment(source, index)
    raw = _raw_string_prefix(source, index)
    if raw is not None:
        return True, _skip_raw_string(source, raw[0], raw[1])
    if not _preceded_by_ident(source, index) and source.startswith(('b"', 'c"'), index):
        return True, _skip_quoted_string(source, index + 1)
    if not _preceded_by_ident(source, index) and source.startswith("b'", index):
        end = _skip_char_literal(source, index + 1)
        if end is not None:
            return True, end
    char = source[index]
    if char == '"':
        return True, _skip_quoted_string(source, index)
    if char == "'":
        end = _skip_char_literal(source, index)
        if end is not None:
            return True, end
    return False, None


def _skip_trivia(source: str, index: int) -> int | None:
    while index < len(source):
        if source[index].isspace():
            index += 1
        elif source.startswith("//", index):
            index = _skip_line_comment(source, index)
        elif source.startswith("/*", index):
            next_index = _skip_block_comment(source, index)
            if next_index is None:
                return None
            index = next_index
        else:
            break
    return index


class _CfgParseError(Exception):
    pass


def _decode_quoted_string(source: str, quote_index: int, end_index: int) -> str | None:
    escapes = {'"': '"', "\\": "\\", "n": "\n", "r": "\r", "t": "\t", "0": "\0"}
    chars: list[str] = []
    index = quote_index + 1
    limit = end_index - 1
    while index < limit:
        char = source[index]
        if char == "\\":
            if index + 1 >= limit or source[index + 1] not in escapes:
                return None
            chars.append(escapes[source[index + 1]])
            index += 2
        else:
            chars.append(char)
            index += 1
    return "".join(chars)


def _tokenize_cfg(text: str) -> list[tuple[str, str]] | None:
    tokens: list[tuple[str, str]] = []
    index = 0
    while True:
        skipped = _skip_trivia(text, index)
        if skipped is None:
            return None
        index = skipped
        if index >= len(text):
            return tokens
        raw = _raw_string_prefix(text, index)
        if raw is not None:
            hashes, quote_index = raw
            if not text.startswith("r", index):
                return None
            end = _skip_raw_string(text, hashes, quote_index)
            if end is None:
                return None
            tokens.append(("STR", text[quote_index + 1 : end - 1 - hashes]))
            index = end
            continue
        char = text[index]
        if char == '"':
            end = _skip_quoted_string(text, index)
            if end is None:
                return None
            decoded = _decode_quoted_string(text, index, end)
            if decoded is None:
                return None
            tokens.append(("STR", decoded))
            index = end
        elif _is_ident_start(char):
            end = index + 1
            while end < len(text) and _is_ident_continue(text[end]):
                end += 1
            tokens.append(("IDENT", text[index:end]))
            index = end
        elif text.startswith("::", index):
            tokens.append(("PUNCT", "::"))
            index += 2
        elif char in "(),=":
            tokens.append(("PUNCT", char))
            index += 1
        else:
            return None


class _CfgEvaluator:
    """Evaluate a Rust cfg(...) predicate under Kleene three-valued logic.

    Production builds always have `test = False` and `feature = "native-probe"`
    disabled (`False`). All other predicates (e.g. `windows`, other features)
    stay `None` (unknown) so only items provably excluded from every production
    build evaluate to `False`.
    """

    def __init__(self, tokens: list[tuple[str, str]]) -> None:
        self._tokens = tokens
        self._pos = 0

    def _peek(self) -> tuple[str, str] | None:
        return self._tokens[self._pos] if self._pos < len(self._tokens) else None

    def _expect(self, kind: str, value: str | None = None) -> str:
        token = self._peek()
        if token is None or token[0] != kind or (value is not None and token[1] != value):
            raise _CfgParseError
        self._pos += 1
        return token[1]

    def parse(self) -> bool | None:
        result = self._predicate()
        if self._peek() is not None:
            raise _CfgParseError
        return result

    def _predicate(self) -> bool | None:
        parts = [self._expect("IDENT")]
        while self._peek() == ("PUNCT", "::"):
            self._pos += 1
            parts.append(self._expect("IDENT"))
        name = "::".join(parts)

        nxt = self._peek()
        if nxt == ("PUNCT", "("):
            self._pos += 1
            args: list[bool | None] = []
            while self._peek() != ("PUNCT", ")"):
                args.append(self._predicate())
                if self._peek() == ("PUNCT", ","):
                    self._pos += 1
                elif self._peek() != ("PUNCT", ")"):
                    raise _CfgParseError
            self._expect("PUNCT", ")")
            if name == "not":
                if len(args) != 1:
                    raise _CfgParseError
                return None if args[0] is None else not args[0]
            if name == "all":
                if any(arg is False for arg in args):
                    return False
                return True if all(arg is True for arg in args) else None
            if name == "any":
                if any(arg is True for arg in args):
                    return True
                return False if all(arg is False for arg in args) else None
            return None
        if nxt == ("PUNCT", "="):
            self._pos += 1
            value = self._expect("STR")
            return False if name == "feature" and value == "native-probe" else None
        if name in {"test", "false"}:
            return False
        if name == "true":
            return True
        return None


def _cfg_production_enabled(predicate: str) -> bool | None:
    tokens = _tokenize_cfg(predicate)
    if tokens is None:
        return None
    try:
        return _CfgEvaluator(tokens).parse()
    except _CfgParseError:
        return None


def _parse_outer_cfg_attribute(source: str, hash_index: int) -> tuple[bool | None, int] | None:
    cursor = _skip_trivia(source, hash_index + 1)
    if cursor is None or cursor >= len(source) or source[cursor] != "[":
        return None
    cursor = _skip_trivia(source, cursor + 1)
    if cursor is None or not _starts_keyword(source, cursor, "cfg"):
        return None
    cursor = _skip_trivia(source, cursor + 3)
    if cursor is None or cursor >= len(source) or source[cursor] != "(":
        return None
    open_paren = cursor
    cursor += 1
    depth = 1
    while cursor < len(source) and depth:
        matched, next_index = _skip_comment_or_literal(source, cursor)
        if matched:
            if next_index is None:
                return None
            cursor = next_index
            continue
        if source[cursor] == "(":
            depth += 1
        elif source[cursor] == ")":
            depth -= 1
            if depth == 0:
                break
        cursor += 1
    if depth != 0:
        return None
    close_paren = cursor
    cursor = _skip_trivia(source, close_paren + 1)
    if cursor is None or cursor >= len(source) or source[cursor] != "]":
        return None
    enabled = _cfg_production_enabled(source[open_paren + 1 : close_paren])
    return enabled, cursor + 1


def _cfg_item_end(source: str, start: int) -> int | None:
    """Find the end of the Rust item or statement following a cfg attribute.

    Returns `None` (fail closed) on unterminated constructs so malformed input
    cannot hide trailing product code.
    """
    parens = brackets = braces = 0
    index = start
    while index < len(source):
        matched, next_index = _skip_comment_or_literal(source, index)
        if matched:
            if next_index is None:
                return None
            index = next_index
            continue

        char = source[index]
        if char == "(":
            parens += 1
        elif char == ")":
            if parens == 0:
                return index if brackets == 0 and braces == 0 else None
            parens -= 1
        elif char == "[":
            brackets += 1
        elif char == "]":
            if brackets == 0:
                return index if parens == 0 and braces == 0 else None
            brackets -= 1
        elif char == "{":
            braces += 1
        elif char == "}":
            if braces == 0:
                return index if parens == 0 and brackets == 0 else None
            braces -= 1
            if braces == 0 and parens == 0 and brackets == 0:
                after = _skip_trivia(source, index + 1)
                if after is None:
                    return None
                if _starts_keyword(source, after, "else"):
                    index = after + 4
                    continue
                return index + 1
        elif char in ";," and parens == 0 and brackets == 0 and braces == 0:
            return index + 1
        index += 1
    return None


def _strip_probe_and_test_items(source: str) -> str:
    chunks: list[str] = []
    index = 0
    while index < len(source):
        matched, next_index = _skip_comment_or_literal(source, index)
        if matched:
            if next_index is None:
                chunks.append(source[index:])
                break
            chunks.append(source[index:next_index])
            index = next_index
            continue
        if source[index] == "#":
            parsed = _parse_outer_cfg_attribute(source, index)
            if parsed is not None:
                enabled, attr_end = parsed
                if enabled is False:
                    item_start = _skip_trivia(source, attr_end)
                    item_end = None if item_start is None else _cfg_item_end(source, item_start)
                    if item_end is not None:
                        index = item_end
                        continue
        chunks.append(source[index])
        index += 1
    return "".join(chunks)


class ProbeBoundaryTests(unittest.TestCase):
    def _assert_product_clean(self, text: str) -> None:
        product = _strip_probe_and_test_items(text)
        self.assertNotRegex(product, r'feature\s*=\s*(?:r#*)?"native-probe"')
        self.assertNotIn("native_probe::", product)
        self.assertNotIn("probe_content!", product)
        # Hotkey conflict probing is a real product feature.
        self.assertNotRegex(product, r"\bfn probe_(?!hotkey\b)\w+")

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
                self._assert_product_clean(path.read_text(encoding="utf-8"))

    def test_cfg_filter_keeps_conditions_that_can_compile_in_production(self):
        production_reachable = [
            '#[cfg(not(feature = "native-probe"))]\nfn f() { native_probe::leak(); }',
            '#[cfg(any(windows, feature = "native-probe"))]\nfn f() { native_probe::leak(); }',
            '#[cfg(not(all(windows, feature = "native-probe")))]\nfn f() { native_probe::leak(); }',
            '#[cfg(any(not(feature = "native-probe"), test))]\nfn f() { native_probe::leak(); }',
            '#[cfg(any(windows, test))]\nfn probe_leak() {}',
            '#[cfg(unknown(feature = "native-probe"))]\nfn f() { native_probe::leak(); }',
            '#[cfg(feature = "native-probe" ???)]\nfn f() { native_probe::leak(); }',
            '#[cfg_attr(feature = "native-probe", allow(dead_code))]\nfn f() {}',
            'fn f() { let _ = cfg!(feature = "native-probe"); }',
            '#[cfg(feature = "native-probe")]\nfn unclosed() {\nfn prod() { native_probe::leak(); }',
        ]
        for snippet in production_reachable:
            with self.subTest(snippet=snippet):
                with self.assertRaises(AssertionError):
                    self._assert_product_clean(snippet)

    def test_cfg_filter_strips_only_excluded_items_and_respects_rust_lexing(self):
        clean_snippet = """
        #[cfg(feature = "native-probe")]
        #[allow(dead_code)]
        fn probe_state() {
            let quote = '"';
            let brace = '}';
            let raw = r#"} native_probe::ok()"#;
            let _life: &'static str = raw;
            let _ = (quote, brace);
        }

        #[cfg(all(windows, feature = "native-probe",))]
        fn probe_branch(flag: bool) {
            if flag { native_probe::a(); } else { native_probe::b(); }
        }

        #[cfg(any(test, all(windows, feature = "native-probe")))]
        fn probe_helper() {}

        #[cfg(test)]
        mod tests {
            fn probe_only_test() { native_probe::fixture(); }
        }

        pub fn probe_hotkey() {}
        """
        self._assert_product_clean(clean_snippet)

        leaks_after_boundary = [
            'struct S {\n    #[cfg(feature = "native-probe")]\n    x: u64\n}\nfn prod() { native_probe::leak(); }',
            '/*\n#[cfg(feature = "native-probe")]\n*/\nfn prod() { native_probe::leak(); }',
            'const DOC: &str = r#"\n#[cfg(feature = "native-probe")]\n"#;\nfn prod() { native_probe::leak(); }',
            '#[cfg(feature = "native-probe")]\nfn probe_if() { if true {} else {} }\nfn prod() { native_probe::leak(); }',
            'fn f() {\n    #[cfg(feature = "native-probe")]\n    if true { native_probe::ok(); } else { native_probe::ok(); }\n    elsewhere(native_probe::leak());\n}',
        ]
        for snippet in leaks_after_boundary:
            with self.subTest(snippet=snippet):
                with self.assertRaises(AssertionError):
                    self._assert_product_clean(snippet)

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
