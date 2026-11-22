"""Verify completed PNG reviews after an isolated popup run's review timeout.

Reads evidence only. The original runtime result is never altered and remains a
failed run; this audit reports runtime and late visual evidence separately.
"""
if not __debug__:
    raise SystemExit("Acceptance requires assertions. Run Python without -O or PYTHONOPTIMIZE.")

import argparse
import hashlib
import json
from pathlib import Path


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    directory = parser.parse_args().directory.resolve()
    names = ("result.json", "visual-review-request.json", "review-root.json", "review-modes.json")
    records = {name: json.loads((directory / name).read_text(encoding="utf-8")) for name in names}
    run = records["result.json"]
    request = records["visual-review-request.json"]
    checks = run["checks"]
    assert run["status"] == "failed_popup_checks"
    assert len(checks) == run["expected_check_count"] == run["completed_check_count"] == 10
    assert all(item["passed"] is True for item in checks[:-1])
    assert checks[-1]["name"] == "popup_required_screenshot_review" and checks[-1]["passed"] is False
    assert checks[-1]["evidence"]["error"] == "AssertionError: Timed out: mandatory screenshot-bound popup review"
    assert not run["cleanup_errors"] and "fatal" not in run
    assert run["icon_after_cleanup"]["present"] is False
    for name in ("exit", "activation_exit"):
        assert run[name]["code"] == 0 and run[name]["terminated_by_harness"] is False
    reviewed = {}
    for name in names[2:]:
        part = records[name]
        assert part["reviewer_notes"].strip()
        assert not (reviewed.keys() & part["captures"].keys())
        reviewed.update(part["captures"])
    assert len(reviewed) == 34 and reviewed.keys() == request["captures"].keys()
    for name, expected in request["captures"].items():
        image = (directory / expected["file"]).resolve()
        assert image.parent == directory and image.suffix == ".png"
        observed = reviewed[name]
        assert observed["matches_expectation"] is True and observed["notes"].strip()
        assert observed["sha256"] == expected["sha256"] == digest(image)
    report = {
        "status": "runtime_passed_visual_review_completed_after_timeout",
        "original_run_status": run["status"],
        "original_run_modified": False,
        "runtime_checks_passed": len(checks) - 1,
        "runtime_check_names": [item["name"] for item in checks[:-1]],
        "original_review_gate": "failed: 300-second review deadline elapsed",
        "late_visual_review": {"captures": len(reviewed), "matched": len(reviewed), "sha256_verified": True},
        "normal_primary_and_activation_helper_exit": True,
        "owned_tray_absent_after_cleanup": True,
        "source_sha256": {name: digest(directory / name) for name in names},
        "auditor_sha256": digest(Path(__file__)),
        "limitations": ["This is a supplemental read-only evidence audit, not a passing rerun of the original ten-gate collector.", "Only the captured Windows 96-DPI light-theme states are covered."],
    }
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
