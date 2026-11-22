"""Generate silent, tagged WAVs and original artwork for paired UI captures."""
import io
import math
from pathlib import Path
import struct
import sys

from PIL import Image, ImageDraw


def chunk(kind, data):
    return kind + struct.pack('<I', len(data)) + data + b'\0' * (len(data) % 2)


def frame(kind, data):
    return kind.encode() + struct.pack('>I', len(data)) + b'\0\0' + data


def create(destination):
    destination.mkdir(parents=True, exist_ok=False)
    cover = Image.new('RGB', (512, 512))
    for y in range(512):
        for x in range(512):
            glow = math.exp(-((x - 180) ** 2 + (y - 145) ** 2) / 30000)
            rose = math.exp(-((x - 420) ** 2 + (y - 390) ** 2) / 17000)
            cover.putpixel((x, y), (int(18 + 70 * glow + 70 * rose), int(16 + 70 * glow), int(50 + 130 * glow + 50 * rose)))
    draw = ImageDraw.Draw(cover)
    draw.ellipse((120, 70, 330, 280), fill=(220, 225, 246))
    draw.ellipse((167, 43, 350, 243), fill=(65, 63, 135))
    for i in range(28):
        x, y = (i * 137 + 27) % 500, (i * 71 + 11) % 470
        draw.ellipse((x, y, x + 2, y + 2), fill=(199, 200, 241))
    draw.rectangle((0, 420, 512, 512), fill=(20, 18, 52))
    cover.save(destination / 'cover.png')
    encoded = io.BytesIO()
    cover.save(encoded, format='JPEG', quality=95)
    lines = ['夜色缓缓流动', '遠くの灯りをたどって', '风经过窗边', '城市的另一面', '沿着河岸散步', '把时间留在此刻', '月明かりの下で', '静かな夜に歌う']
    titles = ['月明かりの宴', '夜色缓缓流动', 'Pastoral', '七ツ風', '城市的另一面', '夜空を見上げて', '星屑のメロディ', '窓辺の風', 'Midnight Walk', '帰り道', '灯火', 'Dreaming Again']
    samples = 40 * 32000
    prefix = b'WAVE' + chunk(b'fmt ', struct.pack('<HHIIHH', 1, 1, 16000, 32000, 2, 16))
    for index, title in enumerate(titles):
        tags = b''.join(frame(k, b'\x01' + value.encode('utf-16')) for k, value in [('TIT2', title), ('TPE1', 'Visual Study'), ('TALB', '夜を歩く')])
        tags += frame('APIC', b'\x00image/jpeg\x00\x03\x00' + encoded.getvalue())
        n = len(tags)
        id3 = b'ID3\x03\0\0' + bytes([(n >> shift) & 127 for shift in (21, 14, 7, 0)]) + tags
        metadata = chunk(b'id3 ', id3)
        stem = destination / f'{index + 1:02d} - {title}'
        with stem.with_suffix('.wav').open('xb') as stream:
            stream.write(b'RIFF' + struct.pack('<I', len(prefix) + 8 + samples + len(metadata)) + prefix)
            stream.write(b'data' + struct.pack('<I', samples))
            stream.seek(samples, io.SEEK_CUR)
            stream.write(metadata)
        stem.with_suffix('.lrc').write_text('\n'.join(f'[00:{2 + i * 4:05.2f}]{text}' for i, text in enumerate(lines)), encoding='utf-8')


if __name__ == '__main__':
    create(Path(sys.argv[1]))
