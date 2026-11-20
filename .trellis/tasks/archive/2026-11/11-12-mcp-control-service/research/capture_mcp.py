"""Paired MCP settings evidence using isolated, owned desktop processes."""
import argparse
import json
import os
from pathlib import Path
import socket
import sys
import time
import unicodedata

ROOT = next(p for p in Path(__file__).resolve().parents if (p / 'Cargo.toml').is_file() and (p / 'apps/desktop-gpui').is_dir())
sys.path.insert(0, str(ROOT / 'tools/performance/native'))
from capture import sha256, write_json
from fixture import OwnedChild
from windows import NativeWindow, dpi_aware, require_isolated_desktop, user, process_sample, private_working_set, host_load


def available_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def native(binary, out, env):
    import cv2
    import numpy as np
    import psutil
    import subprocess
    import wave
    import win32crypt
    from rapidocr_onnxruntime import RapidOCR
    from embedded import EmbeddedEndpoint

    profile = out / 'profile'
    profile.mkdir()
    (profile / '.cursor').mkdir()
    write_json(profile / '.cursor/mcp.json', {'unrelated': 42})
    write_json(profile / 'preferences.json', dict(close_action='quit', remember_close_choice=True,
        global_enabled=False, system_media_controls=False, color_mode='Light'))
    probe = out / 'probe'
    child = OwnedChild(binary, out / 'child', dict(env, LYNE_DATA_DIR=str(profile), USERPROFILE=str(profile),
        RUST_LOG='warn,lyne_desktop_gpui::mcp=info'),
        args=('--native-probe', str(probe), '--probe-no-activate'))
    window, endpoint = None, None
    port = 14559
    try:
        endpoint = EmbeddedEndpoint(child, probe)
        window = NativeWindow(child.process, 1200, 1040)
        scale = user.GetDpiForWindow(window.hwnd) / 96
        cv2.setNumThreads(1)
        ocr = RapidOCR(use_angle_cls=False, intra_op_num_threads=2, inter_op_num_threads=1)

        def read(stage, *labels):
            deadline = time.monotonic() + 45
            previous = None
            while True:
                image, *_ = window.capture()
                rows = ocr(np.asarray(image))[0] or []
                points = {}
                for box, text, _ in rows:
                    text = unicodedata.normalize('NFKC', text).replace(' ', '').lstrip('●')
                    # OCR drops the single horizontal stroke in this actual button.
                    if text == '键配置': text = '一键配置'
                    points[text] = (round((box[0][0] + box[2][0]) / (2*scale)),
                        round((box[0][1] + box[2][1]) / (2*scale)))
                if all(label in points for label in labels):
                    current = [points[label] for label in labels]
                    if previous == current:
                        image.save(out / f'{stage}.png')
                        return points
                    previous = current
                else:
                    previous = None
                if time.monotonic() >= deadline:
                    image.save(out / f'{stage}-failed.png')
                    raise RuntimeError(f'{stage}: expected {labels}, got {list(points)}')
                time.sleep(.15)

        def listening():
            return [c.laddr.port for c in psutil.Process(child.process.pid).net_connections(kind='tcp')
                if c.status == psutil.CONN_LISTEN]

        def idle():
            time.sleep(1)
            first = process_sample(child.process.pid)
            resident = private_working_set(child.process.pid)
            host = host_load()
            start = time.monotonic()
            time.sleep(15)
            last = process_sample(child.process.pid)
            elapsed = time.monotonic() - start
            return dict(first=first, last=last, seconds=elapsed, resident=resident, host=host, host_end=host_load(),
                one_core_cpu_percent=100*(last['cpu_seconds'] - first['cpu_seconds'])/elapsed)

        def open_settings(stage):
            window.click(999, 32)
            window.click(*read(stage + '-menu', '全局设置')['全局设置'])
            window.click(*read(stage + '-settings', 'AI集成')['AI集成'])
            return read(stage, '启用MCP服务')

        read('library', '音乐库为空')
        assert listening() == []
        cold = idle()
        open_settings('initial')
        disabled = read('disabled', '启用MCP服务', 'MCP服务未运行')
        window.click(1036, disabled['启用MCP服务'][1] + 10)
        enabled = read('enabled', 'MCP服务运行中', '监听端口', '配置')
        assert listening() == [port], listening()
        # The real port stepper saves the desired port without silently rebinding.
        with socket.socket() as test:
            test.bind(('127.0.0.1', port + 1))
        window.click(1034, enabled['监听端口'][1] + 10)
        read('port-edited', str(port + 1), '重启服务')
        assert listening() == [port]
        window.click(*enabled['重启服务'])
        enabled = read('port-restarted', f'http://127.0.0.1:{port + 1}/mcp', '配置')
        with socket.socket() as test:
            test.bind(('127.0.0.1', port))
        port += 1
        assert listening() == [port]
        window.click(*enabled['配置'])
        config = read('config', 'MCP配置详情', 'Cursor', '一键配置')
        window.click(*config['一键配置'])
        confirm = read('confirm', '确认', '取消')
        window.click(*confirm['取消'])
        read('cancelled', '一键配置')
        assert json.loads((profile / '.cursor/mcp.json').read_text()) == {'unrelated': 42}
        window.click(*config['一键配置'])
        window.click(*read('confirm-again', '确认', '取消')['确认'])
        read('configured', '已配置')
        merged = json.loads((profile / '.cursor/mcp.json').read_text())
        assert merged['unrelated'] == 42 and 'lyne' in merged['mcpServers']
        window.key(27)
        read('settings-restored', '监听端口')
        window.key(27)
        read('settings-closed', '音乐库为空')
        # Warm the same settings/config text before comparing optional runtime cost.
        rows = open_settings('warm-disable')
        window.click(1036, rows['启用MCP服务'][1] + 10)
        read('warm-disabled', 'MCP服务未运行')
        window.key(27)
        read('warm-baseline', '音乐库为空')
        assert listening() == []
        baseline = idle()
        rows = open_settings('warm-enable')
        window.click(1036, rows['启用MCP服务'][1] + 10)
        read('warm-enabled', 'MCP服务运行中')
        window.key(27)
        read('warm-active', '音乐库为空')
        active = idle()
        write_json(out / 'idle-diagnostic.json', dict(cold=cold, disabled=baseline, enabled=active))
        music = profile / 'music'
        music.mkdir()
        for name in ['a', 'b']:
            with wave.open(str(music / f'mcp-fixture-{name}.wav'), 'wb') as audio:
                audio.setnchannels(2)
                audio.setsampwidth(2)
                audio.setframerate(48000)
                audio.writeframes(bytes(48000 * 40 * 4))
        endpoint.request('/domain/library/scan', {'path': str(music)})
        deadline = time.monotonic() + 20
        while len(endpoint.request('/domain/library/track_summaries')['tracks']) != 2:
            if time.monotonic() > deadline:
                raise RuntimeError('local scanner did not finish')
            time.sleep(.1)
        saved = json.loads((profile / 'mcp-private.json').read_text())
        key = win32crypt.CryptUnprotectData(bytes(saved['protected_key']), None, None, None, 1)[1].hex()
        def sdk(stage, **options):
            run = subprocess.run(['node', str(Path(__file__).with_name('sdk-client.mjs'))],
                input=json.dumps(dict(port=port, key=key, **options)), capture_output=True, text=True, timeout=60)
            (out / f'{stage}-stderr.log').write_text(run.stderr)
            assert run.returncode == 0, run.stderr
            write_json(out / f'{stage}.json', json.loads(run.stdout))
        sdk('sdk')
        tracks = sorted(endpoint.request('/domain/library/track_summaries')['tracks'], key=lambda t: t['title'])
        ids = [t['media_id'] for t in tracks]
        endpoint.request('/domain/library/queue_from_media_ids', {'media_ids': ids, 'start_media_id': ids[0]})
        deadline = time.monotonic() + 10
        while True:
            state = endpoint.state()
            if state['is_playing'] and not state['is_loading'] and state['current_time'] >= .2:
                break
            if time.monotonic() > deadline:
                raise RuntimeError('two-track queue did not start')
            time.sleep(.1)
        sdk('sdk-navigation', navigation=True)
        # Disable through the actual UI, then re-enable and quit while listening.
        open_settings('final-settings')
        rows = read('enabled-again', '启用MCP服务', 'MCP服务运行中')
        window.click(1036, rows['启用MCP服务'][1] + 10)
        read('disabled-again', 'MCP服务未运行')
        assert listening() == []
        with socket.socket() as test:
            test.bind(('127.0.0.1', port))
        released = idle()
        window.click(1036, rows['启用MCP服务'][1] + 10)
        read('quit-enabled', 'MCP服务运行中')
        assert listening() == [port]
        evidence = dict(dpi=scale*96, viewport=[1200,1040], cold=cold, disabled=baseline, enabled=active,
            released_after_playback=released, disable_released_port=True, config_cancel_preserved=True,
            config_confirm_preserved_unknown_fields=True, port_edit_requires_restart=True)
    finally:
        def quit_window():
            window.key(27)
            time.sleep(.4)
            window.click(1168, 32)
        if sys.exc_info()[0] and endpoint:
            endpoint.ROUTES = {**endpoint.ROUTES, '/quit': 'quit'}
            child.close(lambda: endpoint.request('/quit'))
        else:
            child.close(quit_window if window else None)
        if endpoint:
            endpoint.close()
    assert child.exit['code'] == 0 and not child.exit['terminated_by_harness'], child.exit
    with socket.socket() as test:
        test.bind(('127.0.0.1', port))
    evidence['quit_released_port'] = True
    audit = (out / 'child/stderr.log').read_text(errors='replace')
    writes = [line for line in audit.splitlines() if 'MCP write tool=' in line]
    for tool in ['play_track', 'pause', 'seek', 'play', 'stop', 'next_track', 'previous_track']:
        assert any(f'tool={tool} ' in line and 'outcome=completed' in line for line in writes), tool
    assert key not in audit and all(str(music) not in line for line in writes)
    write_json(out / 'write-audit.json', writes)
    return evidence


def reference(binary, out, env):
    from playwright.sync_api import sync_playwright
    profile = out / 'profile'
    data = profile / 'UserData'
    config = data / 'app-data/config'
    config.mkdir(parents=True)
    roaming, local = profile / 'AppData/Roaming', profile / 'AppData/Local'
    roaming.mkdir(parents=True)
    local.mkdir(parents=True)
    (profile / '.cursor').mkdir()
    write_json(profile / '.cursor/mcp.json', {})
    write_json(config / 'settings.json', {'system': {'onboardingCompleted': True, 'agreedAgreementVersion': 3,
        'mcp': {'enabled': False, 'port': 14559},
        'networkProxy': {'protocol': 'http', 'host': '127.0.0.1', 'port': 9, 'username': '', 'password': ''}}, 'appearance': {'themeMode': 'light'}})
    child = OwnedChild(binary, out / 'child', dict(env, PORTABLE_EXECUTABLE_DIR=str(profile),
        APPDATA=str(roaming), LOCALAPPDATA=str(local), USERPROFILE=str(profile)), args=(
        f'--user-data-dir={data}', '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1',
        '--proxy-server=' + env['HTTP_PROXY'], '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost',
        '--disable-background-networking', '--disable-component-update'))
    try:
        window = NativeWindow(child.process, 1200, 1040)
        deadline = time.monotonic() + 20
        port_file = data / 'DevToolsActivePort'
        while not port_file.exists() and time.monotonic() < deadline:
            time.sleep(.1)
        port = int(port_file.read_text().splitlines()[0])
        import psutil
        assert any(c.status == psutil.CONN_LISTEN and c.laddr == ('127.0.0.1', port)
            for c in psutil.Process(child.process.pid).net_connections(kind='tcp'))
        with sync_playwright() as driver:
            browser = driver.chromium.connect_over_cdp(f'http://127.0.0.1:{port}', timeout=10000)
            page = next(p for p in browser.contexts[0].pages if p.url.startswith('file:') and 'index.html' in p.url and 'tray' not in p.url.partition('#')[2])
            page.set_default_timeout(10000)
            page.wait_for_function('document.body.innerText.trim().length > 0')
            page.keyboard.press('Control+,')
            page.get_by_text('AI 集成', exact=True).first.click()
            page.get_by_text('启用 MCP 服务', exact=True).wait_for()
            page.screenshot(path=out / 'disabled.png', animations='disabled')
            write_json(out / 'dom.json', page.locator('body').inner_text())
            # Toggle only the application-owned local service in this temporary profile.
            switches = page.get_by_role('switch')
            assert switches.count() == 1, switches.count()
            switches.click()
            page.get_by_text('MCP 服务运行中', exact=True).wait_for()
            page.screenshot(path=out / 'enabled.png', animations='disabled')
            page.get_by_text('配置', exact=True).last.click()
            page.locator('pre').filter(has_text='mcpServers').first.wait_for()
            page.screenshot(path=out / 'config.png', animations='disabled')
            evidence = dict(url=page.url, asar_sha256=sha256(binary.parent / 'resources/app.asar'),
                dpi=user.GetDpiForWindow(window.hwnd), viewport=page.evaluate('[innerWidth,innerHeight]'))
            page.keyboard.press('Escape')
            switches.click()
            page.get_by_text('MCP 服务未运行', exact=True).wait_for()
            child.close(lambda: page.evaluate('window.api.window.quit()'))
            assert child.exit['code'] == 0 and not child.exit['terminated_by_harness'], child.exit
            return evidence
    finally:
        child.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('side', choices=['reference', 'native'])
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    require_isolated_desktop()
    dpi_aware()
    # Project rule: never redirect acceptance reads/writes to another drive.
    for path in (args.binary.absolute(), args.out.absolute()):
        if not path.is_relative_to(ROOT):
            raise ValueError('Acceptance binaries and outputs must remain inside the project')
    binary, out = args.binary.resolve(strict=True), args.out.resolve()
    if not binary.is_relative_to(ROOT) or not out.is_relative_to(ROOT):
        raise ValueError('Acceptance paths must not escape through links')
    out.mkdir(parents=True, exist_ok=False)
    temporary = out / 'temp'
    temporary.mkdir()
    os.environ['TEMP'] = os.environ['TMP'] = str(temporary)
    proxy = 'http://127.0.0.1:9'
    env = dict(HTTP_PROXY=proxy, HTTPS_PROXY=proxy, ALL_PROXY=proxy, NO_PROXY='localhost,127.0.0.1')
    evidence = (reference if args.side == 'reference' else native)(binary, out, env)
    write_json(out / 'evidence.json', dict(binary=str(binary), sha256=sha256(binary), **evidence))


if __name__ == '__main__':
    main()
