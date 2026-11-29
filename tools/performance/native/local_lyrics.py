"""Offline local lyric library acceptance on an inactive, owned Win32 desktop."""
import argparse
import importlib.util
import io
import json
import os
from pathlib import Path
import struct
import time
from xml.sax.saxutils import escape

import cv2
import numpy as np
import psutil
import win32con
import win32gui
import win32process
from rapidocr_onnxruntime import RapidOCR
from capture import sha256, write_json
from embedded import EmbeddedEndpoint
from fixture import OwnedChild
from windows import NativeWindow, dpi_aware, user, require_isolated_desktop


def create_lyric_fixture(fixture, music):
    """Own the matching identity independently of the general visual corpus."""
    music.mkdir(parents=True, exist_ok=False)
    cover = io.BytesIO()
    fixture.Image.new('RGB', (256, 256), (64, 58, 128)).save(cover, format='JPEG')
    tags = b''.join(fixture.frame(kind, b'\x01' + text.encode('utf-16')) for kind, text in (
        ('TIT2', 'Midnight Walk'), ('TPE1', 'Visual Study'), ('TALB', 'Local lyric acceptance'),
    ))
    tags += fixture.frame('APIC', b'\x00image/jpeg\x00\x03\x00' + cover.getvalue())
    length = len(tags)
    id3 = b'ID3\x03\0\0' + bytes((length >> shift) & 127 for shift in (21, 14, 7, 0)) + tags
    pcm_bytes = 40 * 16000 * 2
    prefix = b'WAVE' + fixture.chunk(b'fmt ', struct.pack('<HHIIHH', 1, 1, 16000, 32000, 2, 16))
    metadata = fixture.chunk(b'id3 ', id3)
    with (music / 'Midnight Walk.wav').open('xb') as stream:
        stream.write(b'RIFF' + struct.pack('<I', len(prefix) + 8 + pcm_bytes + len(metadata)) + prefix)
        stream.write(b'data' + struct.pack('<I', pcm_bytes))
        stream.seek(pcm_bytes, io.SEEK_CUR)
        stream.write(metadata)
    (music / 'Midnight Walk.lrc').write_text('[00:00]Sidecar baseline\n', encoding='utf-8')


def until(read, accept, timeout=20):
    deadline = time.monotonic() + timeout
    while True:
        value = read()
        if accept(value):
            return value
        if time.monotonic() >= deadline:
            raise TimeoutError(f"condition not reached: {value}")
        time.sleep(.1)


def choose_folder(pid, path):
    def dialogs():
        result = []
        def visit(hwnd, _):
            if win32process.GetWindowThreadProcessId(hwnd)[1] == pid and win32gui.GetClassName(hwnd) == '#32770' and win32gui.IsWindowVisible(hwnd):
                result.append(hwnd)
        win32gui.EnumWindows(visit, None)
        return result
    dialog = until(dialogs, bool)[0]
    require_isolated_desktop(win32process.GetWindowThreadProcessId(dialog)[0])
    children = []
    win32gui.EnumChildWindows(dialog, lambda hwnd, _: children.append(hwnd), None)
    edits = [hwnd for hwnd in children if win32gui.GetClassName(hwnd) == 'Edit' and win32gui.IsWindowVisible(hwnd)]
    if not edits:
        raise RuntimeError(f"folder picker has no edit: {[(win32gui.GetClassName(h), win32gui.GetDlgCtrlID(h)) for h in children]}")
    edit = next((h for h in edits if win32gui.GetDlgCtrlID(h) == 1152), edits[-1])
    win32gui.SendMessage(edit, win32con.WM_SETTEXT, 0, str(path))
    button = win32gui.GetDlgItem(dialog, 1)
    for _ in range(4):
        win32gui.PostMessage(dialog, win32con.WM_COMMAND, 1, button)
        time.sleep(.5)
        if not win32gui.IsWindow(dialog):
            return
    details = [(h,win32gui.GetClassName(h),win32gui.GetDlgCtrlID(h),win32gui.GetWindowText(h),bool(win32gui.IsWindowVisible(h))) for h in children if win32gui.IsWindow(h)]
    write_json(path.parent / 'picker-controls.json', dict(dialog=dialog,edit=edit,button=button,controls=details))
    capture = object.__new__(NativeWindow)
    capture.hwnd = dialog
    capture.capture()[0].save(path.parent / 'picker-failure.png')
    raise RuntimeError(f"folder picker did not accept the owned local path: edit={edit} button={button}")


def run(binary, out, mode, preferences_template):
    if not os.environ.get('CODEX_ACCEPTANCE_DESKTOP'):
        raise RuntimeError('Run through isolated_desktop.py without --background')
    out.mkdir(parents=True, exist_ok=False)
    profile = out / 'profile'
    profile.mkdir()
    preferences = json.loads(preferences_template.read_text(encoding='utf-8'))
    preferences.update(locale='en-US', close_action='quit', remember_close_choice=True,
        global_enabled=False, system_media_controls=False, color_mode=mode, reduce_motion=True,
        local_lyrics=dict(enabled=False, directories=[]), lyric_offsets=[])
    write_json(profile / 'preferences.json', preferences)
    source = Path(__file__).resolve().parents[3] / 'apps/desktop-gpui/scripts/make-visual-fixture.py'
    spec = importlib.util.spec_from_file_location('visual_fixture', source)
    fixture = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(fixture)
    music = out / 'music'
    create_lyric_fixture(fixture, music)
    repo_a, repo_b = out / 'TTML Library', out / 'LRC Library'
    repo_a.mkdir()
    repo_b.mkdir()
    target = repo_a / 'metadata.ttml'
    def ttml(text, title='Midnight Walk'):
        return f'''<tt xmlns:ttm="urn:ttml"><head><meta key="musicName" value="{escape(title)}"/><meta key="artists" value="Visual Study"/></head><body><p begin="0s" end="40s"><span begin="0s" end="40s">{text}</span><span ttm:role="x-bg"><span begin="0s" end="40s">BACKGROUND MUST NOT APPEAR</span><span ttm:role="x-translation">Wrong translation</span></span><span ttm:role="x-translation">Correct translation</span></p></body></tt>'''
    target.write_text(ttml('Repository override'), encoding='utf-8')
    (repo_b / 'tagged.lrc').write_text('[ti:Midnight Walk]\n[ar:Visual Study]\n[00:00]Secondary library', encoding='utf-8')
    cv2.setNumThreads(1)
    ocr = RapidOCR(use_angle_cls=False, intra_op_num_threads=2, inter_op_num_threads=1)
    receipt = dict(binary=str(binary), sha256=sha256(binary), mode=mode,
        preferences_template=str(preferences_template), preferences_sha256=sha256(preferences_template),
        stages={}, snapshots={}, exits=[])
    for launch in range(2):
        stage = out / f'run-{launch}'
        probe = stage / 'probe'
        child = OwnedChild(
            binary,
            stage,
            dict(os.environ, SUMI_DATA_DIR=str(profile.resolve())),
            args=('--native-probe', str(probe), '--probe-no-activate'),
        )
        endpoint = window = None
        try:
            endpoint = EmbeddedEndpoint(child, probe)
            endpoint.ROUTES.update({'/quit':'quit','/counts':'render_counts','/reset':'reset_render_counts','/open':'open_player','/close':'close_player'})
            window = NativeWindow(child.process, 1200, 1000, background=True)
            receipt[f'window_{launch}'] = dict(hwnd=window.hwnd, pid=child.process.pid, client=list(win32gui.GetClientRect(window.hwnd)), dpi=user.GetDpiForWindow(window.hwnd), desktop=os.environ['CODEX_ACCEPTANCE_DESKTOP'], cursor='unavailable on inactive desktop')
            scale = user.GetDpiForWindow(window.hwnd) / 96
            def read(name, *expected):
                time.sleep(.35)
                def collect():
                    image, *_ = window.capture()
                    rows = ocr(np.asarray(image))[0] or []
                    points = {text: [round((box[0][0]+box[2][0])/(2*scale)), round((box[0][1]+box[2][1])/(2*scale))] for box,text,_ in rows}
                    def normalize(text):
                        return text.replace(' ', '').lower()

                    found = {}
                    for word in expected:
                        found[word] = next((pos for text,pos in points.items() if normalize(text)==normalize(word)), None) or next((pos for text,pos in points.items() if normalize(word) in normalize(text)),None)
                    return image,points,found
                image,points,found = until(collect, lambda v: all(v[2].values()), 12)
                image.save(out / f'{name}.png')
                receipt['stages'][name] = points
                write_json(out/'result.json',receipt)
                return found
            def settings():
                window.click(999,32)
                window.click(*read('settings-menu','Global Settings')['Global Settings'])
                window.click(*read('settings-navigation','Lyrics')['Lyrics'])
                return read('repository-settings','Enable local lyric overrides','Configure',
                    'Main lyric text size','Used when following main size is off','Lyric text weight')
            def config():
                value = json.loads((profile/'preferences.json').read_text(encoding='utf-8'))
                value.setdefault('local_lyrics', dict(enabled=False, directories=[]))
                return value
            def snapshot(name, source, text=None):
                value = until(lambda: endpoint.request('/domain/current_lyrics'), lambda v:
                    v['source']==source and (text is None or any(line['text']==text for line in v['lyrics'])))
                receipt['snapshots'][name]=value
                assert not value['error']
                return value
            if launch == 0:
                endpoint.request('/domain/library/scan', {'path':str(music)})
            tracks = until(lambda:endpoint.request('/domain/library/track_summaries')['tracks'],lambda v:len(v)==1)
            track = next(t for t in tracks if t['title']=='Midnight Walk')
            endpoint.request('/domain/library/queue_from_media_ids', {'media_ids':[track['media_id']], 'start_media_id':track['media_id']})
            endpoint.request('/domain/playback/pause')
            if launch:
                saved=config()['local_lyrics']
                assert saved['enabled'] and saved['directories']==[str(repo_a)]
                snapshot('restart', 'local-override:ttml', 'Updated override')
                read('restart-main','Midnight Walk')
                settings()
                window.click(*read('restart-settings','Configure')['Configure'])
                read('restart-repository','TTML Library','Add lyric folders')
                continue
            snapshot('sidecar', 'lrc')
            until(lambda:endpoint.request('/domain/current_lyrics'),lambda v:v['artwork_bytes']>0)
            art=endpoint.request('/domain/current_lyrics')['artwork_revision']
            buttons=settings()
            window.click(1036,buttons['Enable local lyric overrides'][1])
            until(config, lambda v:v['local_lyrics']['enabled'])
            window.click(*buttons['Configure'])
            read('empty-repository','No lyric folders added','Add lyric folders')
            for path in [repo_a,repo_b]:
                window.click(*read('before-add','Add lyric folders')['Add lyric folders'])
                choose_folder(child.process.pid,path)
                until(config,lambda v:str(path) in v['local_lyrics']['directories'])
            read('multiple-repositories','TTML Library','LRC Library','Refresh index')
            value=snapshot('ttml', 'local-override:ttml','Repository override')
            assert value['format']=='TTML' and value['artwork_revision']==art
            assert value['lyrics'][0]['translated']=='Correct translation'
            assert 'BACKGROUND' not in json.dumps(value['lyrics'])
            window.key(27)
            time.sleep(.3)
            window.key(27)
            time.sleep(.3)
            endpoint.request('/open')
            time.sleep(.5)
            read('player-ttml','TTML','Repository override')
            endpoint.request('/close')
            time.sleep(.3)
            settings()
            window.click(*read('configure-again','Configure')['Configure'])
            target.write_text(ttml('Updated override'),encoding='utf-8')
            window.click(*read('before-refresh','Refresh index')['Refresh index'])
            value=snapshot('refreshed','local-override:ttml','Updated override')
            assert value['artwork_revision']==art
            # Remove preferred TTML directory through its visible row action.
            y=read('before-remove','TTML Library')['TTML Library'][1]
            window.click(800,y+7)
            until(config,lambda v:v['local_lyrics']['directories']==[str(repo_b)])
            value=snapshot('fallback-lrc','local-override:lrc','Secondary library')
            assert value['format']=='LRC' and value['artwork_revision']==art
            # Add it again, then remove the secondary directory; persist the exact final set.
            window.click(*read('re-add','Add lyric folders')['Add lyric folders'])
            choose_folder(child.process.pid,repo_a)
            until(config,lambda v:len(v['local_lyrics']['directories'])==2)
            y=read('remove-secondary','LRC Library')['LRC Library'][1]
            window.click(800,y+7)
            until(config,lambda v:v['local_lyrics']['directories']==[str(repo_a)])
            snapshot('restored','local-override:ttml','Updated override')
            window.key(27)
            time.sleep(.3)
            button=read('before-disable','Enable local lyric overrides')['Enable local lyric overrides']
            window.click(1036,button[1])
            until(config,lambda v:not v['local_lyrics']['enabled'])
            value=snapshot('disabled','lrc')
            assert value['artwork_revision']==art
            window.click(1036,button[1])
            until(config,lambda v:v['local_lyrics']['enabled'])
            value=snapshot('enabled','local-override:ttml','Updated override')
            assert value['artwork_revision']==art
            read('enabled-settings','Enable local lyric overrides')
            window.key(27)
            time.sleep(.5)
            endpoint.request('/open')
            time.sleep(.5)
            read('player-updated','TTML','Updated override')
            endpoint.request('/close')
            time.sleep(2)
            endpoint.request('/reset')
            process=psutil.Process(child.process.pid)
            before=process.cpu_times()
            start=time.monotonic()
            time.sleep(7)
            after=process.cpu_times()
            counts=endpoint.request('/counts')['render_counts']
            receipt['idle']=dict(seconds=time.monotonic()-start,cpu_seconds=after.user+after.system-before.user-before.system,rss_bytes=process.memory_info().rss,render_counts=counts)
            assert not any(value for _, value in counts), counts
        except BaseException as error:
            receipt['error'] = f'{type(error).__name__}: {error}'
            if window is not None and child.process.poll() is None:
                window.capture()[0].save(out / f'failure-{launch}.png')
            raise
        finally:
            child.close((lambda:endpoint.request('/quit')) if endpoint else None)
            if endpoint:
                endpoint.close()
            receipt['exits'].append(child.exit)
            write_json(out/'result.json',receipt)
        if child.exit['terminated_by_harness'] or child.exit['code']:
            raise RuntimeError(f'unclean exit: {child.exit}')
    assert all(v['code']==0 and not v['terminated_by_harness'] for v in receipt['exits'])
    receipt['status']='passed'
    write_json(out/'result.json',receipt)


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary',type=Path,required=True)
    parser.add_argument('--out',type=Path,required=True)
    parser.add_argument('--mode',choices=['Light','Dark'],default='Light')
    parser.add_argument('--preferences-template',type=Path,required=True,
        help='Complete preferences emitted by the tested application version in an owned fixture profile')
    args=parser.parse_args()
    dpi_aware()
    run(args.binary.resolve(),args.out.resolve(),args.mode,args.preferences_template.resolve())
