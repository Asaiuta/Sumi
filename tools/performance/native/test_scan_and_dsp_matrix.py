import json
from pathlib import Path
import tempfile
import unittest
from types import SimpleNamespace
import wave

from run import (
    DSP_FORMAT_RATES,
    format_matrix_runs,
    generate_format_fixtures,
    report_arguments,
    summarize_scan_task,
)


class ScanAndDspMatrixTests(unittest.TestCase):
    def test_format_matrix_has_six_fresh_process_runs_and_eighteen_transitions(self):
        runs = format_matrix_runs()
        self.assertEqual(len(runs), 6)
        self.assertEqual(sum(len(run["steps"]) for run in runs), 18)
        self.assertEqual(
            {run["name"] for run in runs},
            {f"cold-{rate}-{channels}ch" for rate in DSP_FORMAT_RATES for channels in (1, 2)},
        )
        for run in runs:
            initial, changed, restored = run["steps"]
            self.assertEqual(initial, restored)
            self.assertNotEqual(initial, changed)

    def test_format_fixtures_encode_all_supported_rate_and_channel_pairs(self):
        with tempfile.TemporaryDirectory() as temporary:
            fixtures = generate_format_fixtures(Path(temporary) / "music", seconds=1)
            self.assertEqual(len(fixtures), 6)
            for (rate, channels), path in fixtures.items():
                with wave.open(str(path), "rb") as stream:
                    self.assertEqual(stream.getframerate(), rate)
                    self.assertEqual(stream.getnchannels(), channels)
                    self.assertEqual(stream.getnframes(), rate)

    def test_real_library_root_is_redacted_from_saved_arguments(self):
        private_root = Path("D:/private/music-library")
        args = SimpleNamespace(library_root=private_root, out=Path("output/run-001"), seconds=5)

        saved = report_arguments(args)

        self.assertEqual(saved["library_root"], "provided")
        self.assertNotIn(str(private_root), json.dumps(saved))

    def test_scan_summary_keeps_aggregates_and_omits_paths_and_track_metadata(self):
        class Endpoint:
            def __init__(self):
                self.responses = iter(
                    (
                        {"task": {"task_id": 7, "path": "D:/private/music-library"}},
                        {
                            "task": {
                                "task_id": 7,
                                "source_path": "D:/private/music-library",
                                "status": "success",
                                "result": {
                                    "scanned_files": 10,
                                    "indexed_files": 8,
                                    "removed_files": 1,
                                    "display_name": "Private Album",
                                },
                                "error": None,
                            }
                        },
                        {"tracks": [{"file_name": "secret.flac", "media_id": "id-1"}]},
                    )
                )

            def command(self, operation, body=None):
                return next(self.responses)

        summary = summarize_scan_task(Endpoint(), Path("D:/private/music-library"), timeout=1)

        self.assertEqual(summary["status"], "success")
        self.assertEqual(summary["indexed_files"], 8)
        self.assertEqual(summary["catalog_track_count"], 1)
        serialized = json.dumps(summary)
        for private_value in ("D:/private/music-library", "Private Album", "secret.flac", "id-1"):
            self.assertNotIn(private_value, serialized)


if __name__ == "__main__":
    unittest.main()
