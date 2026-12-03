#!/usr/bin/env python3
"""Check vendored publications against their recorded, reviewed local delta."""

import argparse
import hashlib
import json
from pathlib import Path


VENDOR = Path(__file__).resolve().parents[1] / "vendor"
MANIFEST = VENDOR / "patches.json"


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def local_changes(name, package):
    source_path = VENDOR / package["source_manifest"]
    if sha256(source_path) != package["source_manifest_sha256"]:
        raise ValueError(f"{name}: original publication manifest changed")
    source = json.loads(source_path.read_text(encoding="utf-8"))
    if isinstance(source, dict):
        source = source["files"]
    original = {entry["path"]: entry["sha256"] for entry in source}
    directory = VENDOR / name
    current = {
        path.relative_to(directory).as_posix(): sha256(path)
        for path in sorted(directory.rglob("*"))
        if path.is_file() and path != source_path
    }
    return {
        "modified": {
            path: current[path]
            for path in sorted(current.keys() & original.keys())
            if current[path] != original[path]
        },
        "added": {path: current[path] for path in sorted(current.keys() - original.keys())},
        "removed": sorted(original.keys() - current.keys()),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--record",
        action="store_true",
        help="record an intentionally reviewed delta after updating its README",
    )
    args = parser.parse_args()
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    valid = True
    for name, package in manifest["packages"].items():
        actual = local_changes(name, package)
        if args.record:
            package["changes"] = actual
        elif actual != package["changes"]:
            valid = False
            print(f"{name}: unrecorded vendor changes")
            for kind, files in actual.items():
                expected = package["changes"][kind]
                if isinstance(files, dict):
                    changed = sorted(
                        path
                        for path in files.keys() | expected.keys()
                        if files.get(path) != expected.get(path)
                    )
                else:
                    changed = sorted(set(files) ^ set(expected))
                if changed:
                    print(f"  {kind}: {', '.join(changed)}")
        print(
            f"{name}: {len(actual['modified'])} modified, "
            f"{len(actual['added'])} added, {len(actual['removed'])} removed"
        )
    if args.record:
        MANIFEST.write_text(
            json.dumps(manifest, indent=2) + "\n", encoding="utf-8", newline="\n"
        )
        print("Recorded vendor delta; review patches.json before committing.")
    return 0 if valid else 1


if __name__ == "__main__":
    raise SystemExit(main())
