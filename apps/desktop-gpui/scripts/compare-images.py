"""Diagnostic pixel comparison of paired client-area captures.

Requires Pillow. This reports differences without masking text or assigning a
visual-parity pass; content/time/DPI and interaction coverage need separate checks.
"""
import argparse
import hashlib
import json
from pathlib import Path

from PIL import Image, ImageChops, ImageEnhance, ImageStat


def compare(reference: Path, native: Path, output: Path) -> dict:
    if reference.samefile(native):
        raise ValueError("The two captures must be separate files")
    with Image.open(reference) as source, Image.open(native) as candidate:
        left, right = source.convert("RGB"), candidate.convert("RGB")
    if left.size != right.size:
        raise ValueError("Pair must use matching client areas; resize is forbidden")
    width, height = left.size
    if width < 960 or height < 640:
        raise ValueError("Desktop capture is below the supported minimum client size")
    difference = ImageChops.difference(left, right)
    regions = {
        "whole": (0, 0, width, height),
        "sidebar": (0, 0, 240, height - 80),
        "header": (240, 0, width, 70),
        "library": (240, 70, width, height - 80),
        "player_bar": (0, height - 80, width, height),
    }
    metrics = {}
    for name, bounds in regions.items():
        stats = ImageStat.Stat(difference.crop(bounds))
        metrics[name] = {
            "bounds": bounds,
            "pixels": (bounds[2] - bounds[0]) * (bounds[3] - bounds[1]),
            "mean_absolute_rgb_0_to_255": sum(stats.mean) / 3,
            "rms_rgb_0_to_255": (sum(value * value for value in stats.rms) / 3) ** 0.5,
        }
    output.mkdir(parents=True, exist_ok=False)
    ImageEnhance.Brightness(difference).enhance(4).save(output / "difference-x4.png")
    Image.blend(left, right, 0.5).save(output / "overlay.png")
    result = {
        "status": "diagnostic_only_not_acceptance",
        "reference_sha256": digest(reference),
        "native_sha256": digest(native),
        "size": left.size,
        "masks": [],
        "regions": metrics,
    }
    (output / "comparison.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    return result


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("native", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.reference, args.native, args.output)["regions"], indent=2))
