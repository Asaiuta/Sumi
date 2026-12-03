"""Check embedded catalogs and Rust product text (no network or build required)."""
import json
from pathlib import Path
import re

APP = Path(__file__).resolve().parents[1]
# Keep offsets intact. Raw strings, comments and ordinary strings are single tokens.
TOKEN = re.compile(r'''//[^\n]*|/\*[\s\S]*?\*/|(?:b?r)(?P<h>\#*)"[\s\S]*?"(?P=h)|b?"(?:\\.|[^"\\])*"|b?'(?:\\.|[^'\\\n])' ''', re.VERBOSE)
HAN = re.compile(r'[\u3400-\u9fff]')


def arguments(source, start):
    """Split a call at top-level commas, ignoring Rust strings and nested calls."""
    parts = []
    depth = 0
    begin = start
    index = start
    while index < len(source):
        token = TOKEN.match(source, index)
        if token:
            index = token.end()
            continue
        char = source[index]
        if char in '([{':
            depth += 1
        elif char in ')]}':
            if not depth:
                return parts + [source[begin:index].strip()]
            depth -= 1
        elif char == ',' and not depth:
            parts.append(source[begin:index].strip())
            begin = index + 1
        index += 1
    return []


def product(source):
    """Mask test items, including early `mod tests;`, without dropping later code."""
    skeleton = TOKEN.sub(lambda m: ' ' * len(m[0]), source)
    chars = list(source)
    for match in re.finditer(r'#\[cfg\(test\)\]', skeleton):
        start = match.start()
        opening = re.search(r'[;{]', skeleton[match.end():])
        if opening is None:
            continue
        end = match.end() + opening.end()
        if skeleton[end - 1] == '{':
            depth = 1
            while depth and end < len(skeleton):
                depth += (skeleton[end] == '{') - (skeleton[end] == '}')
                end += 1
        chars[start:end] = ['\n' if c == '\n' else ' ' for c in source[start:end]]
    return ''.join(chars)


def native_probe_fixture(path):
    """Recognize split probe files through their feature-gated module owner."""
    if path.name != 'probe.rs':
        return False
    for owner in (path.parent / 'mod.rs', path.parent.with_suffix('.rs')):
        if not owner.is_file():
            continue
        source = owner.read_text(encoding='utf-8')
        source = TOKEN.sub(
            lambda match: ' ' * len(match[0]) if match[0].startswith(('//', '/*')) else match[0],
            source,
        )
        return bool(re.search(
            r'#\[cfg\(all\(windows,\s*feature\s*=\s*"native-probe"\)\)\]\s*'
            r'(?:pub(?:\([^)]*\))?\s+)?mod\s+probe\s*;',
            source,
        ))
    return False


def check():
    catalogs = {locale: json.loads((APP / 'locales' / f'{locale}.json').read_text(encoding='utf-8'))
                for locale in ('zh-CN', 'en-US')}
    zh, en = catalogs.values()
    errors = []
    if zh.keys() != en.keys():
        errors.append(f'catalog keys differ: {zh.keys() ^ en.keys()}')
    parameters = lambda value: set(re.findall(r'%\{(\w+)\}', value))
    for key in zh.keys() & en.keys():
        if parameters(zh[key]) != parameters(en[key]):
            errors.append(f'{key}: placeholder mismatch')
        if HAN.search(en[key]) and key != 'settings.chinese':  # Native language name.
            errors.append(f'{key}: Chinese text in English catalog')
    files = 0
    used = set()
    for path in sorted((APP / 'src').rglob('*.rs')):
        # These modules are compiled only as fixtures/tests, not product UI.
        if (path.stem in ('tests', 'integration', 'native_probe') or 'integration' in path.parts
                or native_probe_fixture(path)):
            continue
        files += 1
        source = product(path.read_text(encoding='utf-8'))
        for match in TOKEN.finditer(source):
            token = match[0]
            if token.startswith(('//', '/*')):
                continue
            if HAN.search(token) and not (path.name == 'i18n.rs' and token == '"简体中文"'):
                line = source.count('\n', 0, match.start()) + 1
                errors.append(f'{path.relative_to(APP)}:{line}: hardcoded product text {token[:100]}')
        for match in re.finditer(r'\b(?:tr|tf|tm)!\(\s*"([^"\n]+)"', source):
            key = match[1]
            used.add(key)
            if key not in zh:
                errors.append(f'{path.relative_to(APP)}: missing key {key}')
            else:
                call = source.index('(', match.start()) + 1
                supplied = {arg.partition('=')[0].strip()
                            for arg in arguments(source, call)[1:] if arg}
                if supplied != parameters(zh[key]):
                    errors.append(f'{path.relative_to(APP)}: {key} call parameters differ: {supplied}')
        # Icon helpers consume stable resource identities; translating their
        # argument compiles but silently drops the glyph in both languages.
        icon_calls = {'icon': 0, 'circle': 1, 'ActionButton::new': 1, 'ActionButton::labeled': 2}
        relative = path.relative_to(APP / 'src').as_posix()
        wrappers = {'shell/header.rs': ('button', 1), 'player/mod.rs': ('button', 1),
                    'batch_toolbar.rs': ('button', 2), 'player/offset.rs': ('step', 1),
                    'player/transport.rs': ('command', 1), 'search/dialog.rs': ('section', 1)}
        if relative in wrappers:
            name, index = wrappers[relative]
            icon_calls[name] = index
        for name, index in icon_calls.items():
            for match in re.finditer(r'\b' + re.escape(name) + r'\(', source):
                args = arguments(source, match.end())
                if len(args) > index and re.search(r'\b(?:tr|tf)!', args[index]):
                    line = source.count('\n', 0, match.start()) + 1
                    errors.append(f'{path.relative_to(APP)}:{line}: translated icon identity')
        # Includes stable icon/setting keys and indirect label accessors.
        for match in re.finditer(r'"([a-z_]+\.[a-z_0-9.]+)"', source):
            if match[1] in zh:
                used.add(match[1])
    print(json.dumps(dict(catalog_keys=len(zh), source_files=files,
                         referenced_keys=len(used), errors=errors), ensure_ascii=False, indent=2))
    return bool(errors)


if __name__ == '__main__':
    raise SystemExit(check())
