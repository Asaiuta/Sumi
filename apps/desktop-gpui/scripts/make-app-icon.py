"""Render the Sumi app icon: white rounded card + the five bars from assets/icons/sumi.svg.

The tray icons stay transparent; this one is the application icon used for the
EXE resource, shortcuts and the installer, where a white card keeps the black
mark readable on any wallpaper.
"""
from __future__ import annotations

import argparse
import re
from pathlib import Path

from PIL import Image, ImageDraw

ASSET_ROOT = Path(__file__).resolve().parents[1] / "assets"
SVG_PATH = ASSET_ROOT / "icons" / "sumi.svg"

CANVAS = 1024
CARD_RADIUS = 184
CARD_COLOR = (255, 255, 255, 255)
BAR_COLOR = (0, 0, 0)
SMALL_SIZES = (16, 20, 24, 32)
ICO_SIZES = (16, 20, 24, 32, 48, 64, 128, 256)


def read_bars(svg: Path) -> list[tuple[int, int, int, int, int, float]]:
    text = svg.read_text(encoding="utf-8")
    bars = []
    for match in re.finditer(r"<rect\b([^>]*)/>", text):
        attributes = dict(re.findall(r'(\w+)="([^"]*)"', match.group(1)))
        bars.append(
            (
                int(attributes["x"]),
                int(attributes["y"]),
                int(attributes["width"]),
                int(attributes["height"]),
                int(attributes.get("rx", 0)),
                float(attributes.get("opacity", 1.0)),
            )
        )
    if not bars:
        raise SystemExit(f"no <rect> bars found in {svg}")
    return bars


def render(size: int, bars: list[tuple[int, int, int, int, int, float]]) -> Image.Image:
    """Draw at CANVAS resolution, then downsample so edges stay smooth."""
    card_mask = Image.new("L", (CANVAS, CANVAS), 0)
    ImageDraw.Draw(card_mask).rounded_rectangle(
        (0, 0, CANVAS - 1, CANVAS - 1), radius=CARD_RADIUS, fill=255
    )

    card = Image.new("RGBA", (CANVAS, CANVAS), CARD_COLOR)
    bars_layer = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    bar_draw = ImageDraw.Draw(bars_layer)

    if size < 48:
        # 小尺寸下 SVG 的原始条宽只有 1 像素多，会糊成一团：换成等宽实心的简化声波。
        bar_width, gap = 118, 60
        total = 5 * bar_width + 4 * gap
        left = (CANVAS - total) // 2
        for index, ratio in enumerate((0.42, 0.52, 0.60, 0.52, 0.42)):
            height = CANVAS * ratio
            x = left + index * (bar_width + gap)
            top = (CANVAS - height) / 2
            bar_draw.rounded_rectangle(
                (x, round(top), x + bar_width, round(top + height)),
                radius=bar_width // 2,
                fill=BAR_COLOR + (255,),
            )
    else:
        for x, y, width, height, radius, opacity in bars:
            bar_draw.rounded_rectangle(
                (round(x), round(y), round(x + width), round(y + height)),
                radius=round(radius),
                fill=BAR_COLOR + (round(opacity * 255),),
            )

    composed = Image.alpha_composite(card, bars_layer)
    result = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    result.paste(composed, (0, 0), card_mask)
    return result.resize((size, size), Image.LANCZOS)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--ico", default=str(ASSET_ROOT / "tray" / "sumi-app.ico"))
    parser.add_argument("--preview", default="")
    args = parser.parse_args()

    bars = read_bars(SVG_PATH)
    frames = [(size, render(size, bars)) for size in ICO_SIZES]

    ico_path = Path(args.ico)
    ico_path.parent.mkdir(parents=True, exist_ok=True)
    _, master = max(frames, key=lambda item: item[0])
    master.save(ico_path, format="ICO", sizes=[(size, size) for size, _ in frames])

    if args.preview:
        preview_path = Path(args.preview)
        tiles = [frame for _, frame in frames if frame.size[0] in (16, 24, 32, 48, 128, 256)]
        cell = 260
        sheet = Image.new("RGBA", (cell * len(tiles), cell * 2), (255, 255, 255, 255))
        dark = ImageDraw.Draw(sheet)
        dark.rectangle((0, cell, sheet.width, cell * 2), fill=(32, 32, 36, 255))
        for index, frame in enumerate(tiles):
            for row in range(2):
                paste = frame.copy()
                if row == 1:
                    paste = paste.resize((frame.width, frame.height), Image.LANCZOS)
                sheet.alpha_composite(paste, (index * cell + (cell - frame.width) // 2, row * cell + (cell - frame.height) // 2))
        sheet.convert("RGB").save(preview_path)
    print(f"ico: {ico_path} ({ico_path.stat().st_size} bytes)")
    if args.preview:
        print(f"preview: {args.preview}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
