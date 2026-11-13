import json
from pathlib import Path
import tempfile
import unittest

from embedded import read_json, validate_ready, validate_response
from fixture import generate_audio_workload


class EmbeddedTests(unittest.TestCase):
    def test_owned_identity_and_protocol_are_required(self):
        ready = dict(
            protocol=1,
            pid=42,
            request_event="Local\\LyneProbeRequest-42-123",
            response_event="Local\\LyneProbeResponse-42-123",
        )
        self.assertEqual(validate_ready(ready, 42), ready)
        for changed in (dict(pid=43), dict(protocol=2), dict(request_event="Global\\Other")):
            with self.assertRaises(ValueError):
                validate_ready({**ready, **changed}, 42)

    def test_stale_invalid_and_failed_completion_are_not_success(self):
        self.assertEqual(validate_response(dict(id=2, result={"state": {}}), 2), {"state": {}})
        for value in (dict(id=1, result={}), dict(id=2), dict(id=2, result={}, error="oops"), []):
            with self.assertRaises(ValueError):
                validate_response(value, 2)
        with self.assertRaisesRegex(RuntimeError, "Closing"):
            validate_response(dict(id=2, error="Closing"), 2)

    def test_response_read_is_bounded(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "result.json"
            path.write_text(json.dumps(dict(result="a" * 1024)), encoding="utf-8")
            with self.assertRaises(ValueError):
                read_json(path, 512)

    def test_real_audio_workload_has_distinct_plain_and_timed_lyrics(self):
        with tempfile.TemporaryDirectory() as directory:
            plain, timed = generate_audio_workload(Path(directory) / "music", 1)
            self.assertEqual(plain.read_bytes(), timed.read_bytes())
            self.assertTrue(plain.with_suffix(".lrc").is_file())
            lines = timed.with_suffix(".yrc").read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(lines), 1000)
            self.assertEqual(lines[0].count("("), 51)
            self.assertTrue(lines[0].startswith("[0,5000](0,"))


if __name__ == "__main__":
    unittest.main()
