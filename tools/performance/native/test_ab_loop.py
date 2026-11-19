import tempfile
from pathlib import Path
import unittest
import urllib.error
import urllib.request

from contextlib import redirect_stderr
from io import StringIO
from unittest.mock import patch

from ab_loop import audio_source, main


class AbAudioSourceTests(unittest.TestCase):
    def test_conflicting_http_sources_are_rejected_before_launch(self):
        argv = [
            "ab_loop.py",
            "--binary",
            "unused",
            "--audio",
            "unused",
            "--out",
            "unused",
            "--b",
            "7",
            "--http",
            "--source-url",
            "https://example.com/fixture.wav",
        ]
        with patch("sys.argv", argv), redirect_stderr(StringIO()) as output:
            with self.assertRaises(SystemExit) as rejected:
                main()
        self.assertEqual(rejected.exception.code, 2)
        self.assertIn("not allowed with argument --http", output.getvalue())

    def test_local_source_does_not_start_server(self):
        with tempfile.TemporaryDirectory() as directory:
            audio = Path(directory) / "fixture.wav"
            audio.write_bytes(b"0123456789")
            with audio_source(audio, False) as (source, requests):
                self.assertEqual(source, str(audio))
                self.assertEqual(requests, [])

    def test_loopback_range_and_head_return_exact_file_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            audio = Path(directory) / "fixture.wav"
            audio.write_bytes(bytes(range(256)))
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            with audio_source(audio, True) as (source, requests):
                with opener.open(urllib.request.Request(source, method="HEAD"), timeout=2) as response:
                    self.assertEqual(response.headers["Content-Length"], "256")
                    self.assertEqual(response.read(), b"")
                request = urllib.request.Request(source, headers={"Range": "bytes=30-49"})
                with opener.open(request, timeout=2) as response:
                    self.assertEqual(response.status, 206)
                    self.assertEqual(response.headers["Content-Range"], "bytes 30-49/256")
                    self.assertEqual(response.read(), bytes(range(30, 50)))
                request = urllib.request.Request(source, headers={"Range": "bytes=250-"})
                with opener.open(request, timeout=2) as response:
                    self.assertEqual(response.read(), bytes(range(250, 256)))
                request = urllib.request.Request(source, headers={"Range": "bytes=256-"})
                with self.assertRaises(urllib.error.HTTPError) as invalid:
                    opener.open(request, timeout=2)
                self.assertEqual(invalid.exception.code, 416)
                self.assertEqual(len(requests), 3)


if __name__ == "__main__":
    unittest.main()
