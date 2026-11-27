"""Generate silent, tagged WAVs with the album artwork used by the reference UI."""
import io
from pathlib import Path
import struct
import sys

from PIL import Image

ARTWORK_DIRECTORY = Path(__file__).resolve().parent / 'visual-fixtures'
ALBUM_ARTWORK = {
    '夜行手记': ARTWORK_DIRECTORY / 'night-journal.png',
    '潮汐之间': ARTWORK_DIRECTORY / 'coastal-signal.png',
    '晴天以后': ARTWORK_DIRECTORY / 'after-the-rain.png',
    '秋日信笺': ARTWORK_DIRECTORY / 'autumn-notes.png',
}


def chunk(kind, data):
    return kind + struct.pack('<I', len(data)) + data + b'\0' * (len(data) % 2)


def frame(kind, data):
    return kind.encode() + struct.pack('>I', len(data)) + b'\0\0' + data


def create(destination):
    destination.mkdir(parents=True, exist_ok=False)
    Image.open(ALBUM_ARTWORK['夜行手记']).convert('RGBA').save(destination / 'cover.png')
    lines = ['路灯把影子拉长', '如果明天还下雨', '城市的另一面', '沿着河岸散步', '把时间留在此刻', '月明かりの下で', '静かな夜に歌う', '风经过窗边']
    lyric_times = [0., 3.6, 7.5, 12., 16., 20., 24., 28.]
    tracks = [
        ('晚风吹过旧唱片', '林雨声', '夜行手记'),
        ('凌晨两点的路灯', '林雨声', '夜行手记'),
        ('回家后再说', '林雨声', '夜行手记'),
        ('潮汐之间', '蒋长风', '潮汐之间'),
        ('把海留在窗边', '蒋长风', '潮汐之间'),
        ('晴天以后', '林雨声', '晴天以后'),
        ('晒过的白衬衫', '林雨声', '晴天以后'),
        ('秋日信笺', '许南星', '秋日信笺'),
        ('街角的旧书店', '许南星', '秋日信笺'),
    ]
    samples = 40 * 32000
    prefix = b'WAVE' + chunk(b'fmt ', struct.pack('<HHIIHH', 1, 1, 16000, 32000, 2, 16))
    for index, (title, artist, album) in enumerate(tracks):
        album_directory = destination / album
        album_directory.mkdir(exist_ok=True)
        tags = b''.join(frame(k, b'\x01' + value.encode('utf-16')) for k, value in [('TIT2', title), ('TPE1', artist), ('TALB', album)])
        cover_data = ALBUM_ARTWORK[album].read_bytes()
        tags += frame('APIC', b'\x00image/png\x00\x03\x00' + cover_data)
        n = len(tags)
        id3 = b'ID3\x03\0\0' + bytes([(n >> shift) & 127 for shift in (21, 14, 7, 0)]) + tags
        metadata = chunk(b'id3 ', id3)
        stem = album_directory / f'{index + 1:02d} - {title}'
        with stem.with_suffix('.wav').open('xb') as stream:
            stream.write(b'RIFF' + struct.pack('<I', len(prefix) + 8 + samples + len(metadata)) + prefix)
            stream.write(b'data' + struct.pack('<I', samples))
            stream.seek(samples, io.SEEK_CUR)
            stream.write(metadata)
        stem.with_suffix('.lrc').write_text(
            '\n'.join(f'[{int(seconds // 60):02d}:{seconds % 60:05.2f}]{text}' for seconds, text in zip(lyric_times, lines)),
            encoding='utf-8',
        )


if __name__ == '__main__':
    create(Path(sys.argv[1]))
