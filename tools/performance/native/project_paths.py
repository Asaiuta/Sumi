"""Filesystem guards shared by the visual probes: everything stays on the project drive."""

import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


def same_project_drive(path):
    """Resolve an existing input and reject one that lives on another drive."""
    resolved = Path(path).resolve(strict=True)
    if resolved.drive.casefold() != ROOT.drive.casefold():
        raise ValueError(f"path must remain on the AudioPlayer project drive: {resolved}")
    return resolved


def fresh_output(path):
    """Create a new output directory inside the project and scope temporary files to it."""
    out = Path(path).resolve()
    if out == ROOT or not out.is_relative_to(ROOT):
        raise ValueError("output must be a new directory inside AudioPlayer")
    out.mkdir(parents=True)
    temporary = out / "tmp"
    temporary.mkdir()
    for key in ("TEMP", "TMP", "TMPDIR"):
        os.environ[key] = str(temporary)
    return out
