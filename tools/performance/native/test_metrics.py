import csv
from pathlib import Path
import tempfile
import unittest

from metrics import AUDIO_COUNTERS, audio_summary, counter_delta, distribution, parse_presentmon
from run import coverage


class MetricTests(unittest.TestCase):
    def test_quantiles_and_nonfinite_samples(self):
        result = distribution([0, 10, 20, "NA", None, float("nan"), float("inf")])
        self.assertEqual(result["count"], 3)
        self.assertEqual(result["p50"], 10)
        self.assertAlmostEqual(result["p95"], 19)
        self.assertAlmostEqual(result["p99"], 19.8)
        self.assertEqual(distribution([])["status"], "unavailable")

    def test_counter_reset_and_missing_are_not_zero(self):
        self.assertEqual(counter_delta([{"n": 8}, {"n": 1}, {"n": 9}], "n")["status"], "invalid")
        self.assertEqual(counter_delta([{"n": 8}, {}], "n")["status"], "unavailable")
        self.assertEqual(counter_delta([{"n": 8}, {"n": 8}], "n")["delta"], 0)
        self.assertEqual(counter_delta([{"n": 8}, {"n": 11}], "n")["delta"], 3)

    def parse(self, rows, **kwargs):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "presents.csv"
            with path.open("w", newline="", encoding="utf-8-sig") as stream:
                writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
                writer.writeheader()
                writer.writerows(rows)
            return parse_presentmon(path, 42, **kwargs)

    def row(self, stamp, chain="A", displayed="16.67", latency="4", pid="42"):
        return dict(
            ProcessID=pid,
            SwapChainAddress=chain,
            CPUStartQPCTime=str(stamp),
            DisplayedTime=displayed,
            DisplayLatency=latency,
            MsBetweenPresents="16.67",
            MsGPUBusy="1.5",
        )

    def test_filter_and_per_swapchain_denominators(self):
        rows = [
            self.row(90),
            self.row(100),
            self.row(117, displayed="NA", latency="NA"),
            self.row(134),
            self.row(140, displayed="", latency=""),
            self.row(110, chain="B"),
            self.row(160),
            self.row(115, pid="99"),
        ]
        result = self.parse(rows, start_ms=100, end_ms=150, refresh_hz=60, continuous=True)
        self.assertEqual(result["excluded"], {"outside_interval": 2, "other_pid": 1})
        self.assertEqual(len(result["swapchains"]), 2)
        chain = result["swapchains"][0]
        self.assertEqual(chain["rows"], 4)
        self.assertEqual(chain["display_outcomes"]["known_denominator"], 3)
        self.assertEqual(chain["display_outcomes"]["unknown"], 1)
        self.assertAlmostEqual(chain["display_outcomes"]["not_displayed_fraction"], 1 / 3)
        self.assertEqual(chain["measures"]["display_change_interval_ms"]["p50"], 34)
        self.assertEqual(chain["continuous_cadence"]["intervals_over_1_5_refresh"], 1)

    def test_idle_missing_and_single_row_have_no_fake_drops(self):
        result = self.parse([self.row(100)], continuous=False)
        chain = result["swapchains"][0]
        self.assertEqual(chain["continuous_cadence"]["status"], "not_applicable")
        self.assertEqual(chain["measures"]["display_change_interval_ms"]["count"], 0)
        self.assertEqual(self.parse([self.row(100)], start_ms=200)["status"], "unavailable")
        self.assertEqual(self.parse([dict(foo="bar")])["status"], "unavailable")

    def test_2x_aliases_and_cpu_is_not_present_interval(self):
        row = self.row(100)
        del row["MsBetweenPresents"]
        del row["MsGPUBusy"]
        row.update(CPUFrameTime="10", GPUBusy="2")
        chain = self.parse([row])["swapchains"][0]
        self.assertEqual(chain["measures"]["cpu_frame_interval_ms"]["p50"], 10)
        self.assertEqual(chain["measures"]["gpu_execution_ms"]["p50"], 2)
        self.assertEqual(chain["measures"]["present_interval_ms"]["status"], "unavailable")

    def test_audio_requires_actual_callback_progress(self):
        playback = {key: 0 for key in AUDIO_COUNTERS}
        playback.update(
            is_playing=True,
            active_stream_running=True,
            active_stream_matches_current=True,
            is_loading=False,
            current_time_secs=1,
            stream_play_generation=1,
            active_stream_output_sample_rate=48000,
            active_stream_channels=2,
            active_stream_device_id=0,
            position_frames=48000,
        )
        first = dict(snapshot=dict(playback=playback))
        self.assertEqual(audio_summary([first, first])["status"], "invalid")
        last = dict(
            snapshot=dict(
                playback={
                    **playback,
                    "output_callback_activity_count": 7,
                    "current_time_secs": 2,
                    "position_frames": 96000,
                }
            )
        )
        result = audio_summary([first, last])
        self.assertTrue(result["active_playback_verified"])
        self.assertEqual(result["counters"]["underrun_count"]["delta"], 0)
        self.assertEqual(result["health"]["status"], "no_reported_errors")
        self.assertEqual(result["callback_execution_and_deadline_histogram"]["status"], "unavailable")
        last["snapshot"]["playback"]["dsp_stage_error_count"] = 7
        errors = audio_summary([first, last])
        self.assertEqual(errors["status"], "collected")
        self.assertEqual(errors["health"]["status"], "errors_observed")
        self.assertEqual(errors["health"]["nonzero_error_deltas"], {"dsp_stage_error_count": 7})

        last["snapshot"]["playback"]["stream_play_generation"] = 2
        self.assertFalse(audio_summary([first, last])["active_playback_verified"])

    def test_paused_collection_does_not_claim_callback_progress(self):
        playback = {key: 0 for key in AUDIO_COUNTERS}
        playback.update(is_playing=False, is_loading=False)
        samples = [dict(snapshot=dict(playback=playback))] * 2
        result = audio_summary(samples, expect_playing=False)
        self.assertEqual(result["status"], "collected")
        self.assertFalse(result["active_playback_verified"])
        self.assertTrue(result["workload_verified"])
        self.assertEqual(audio_summary(samples)["status"], "invalid")

    def test_empty_report_does_not_pass_coverage(self):
        self.assertFalse(any(coverage({}).values()))

    def test_input_coverage_requires_every_exercised_surface(self):
        collected = dict(status="collected")
        report = dict(ui=dict(input=collected), audio=dict(input=collected))
        self.assertFalse(coverage(report)["input"])
        report["audio"]["input_full"] = dict(status="partial")
        self.assertFalse(coverage(report)["input"])
        report["audio"]["input_full"] = collected
        self.assertTrue(coverage(report)["input"])
        report["audio"]["input"] = dict(status="partial", rapid_transport=dict(passed=False))
        self.assertFalse(coverage(report)["input"])

    def test_presentmon_2_6_qpc_schema_parses(self):
        # PresentMon 2.6 --qpc_time_ms renames the QPC stamp and display columns.
        def row(stamp, displayed="16.67", latency="4"):
            return dict(
                ProcessID="42",
                SwapChainAddress="A",
                CPUStartQPCTimeInMs=str(stamp),
                MsUntilDisplayed=latency,
                MsBetweenPresents="16.67",
                MsGPUBusy="1.5",
                MsRenderPresentLatency=displayed,
            )

        result = self.parse(
            [row(100), row(117, displayed="NA", latency="NA"), row(134), row(151, displayed="", latency="")],
            start_ms=100,
            end_ms=200,
            refresh_hz=60,
            continuous=True,
        )
        self.assertEqual(result["status"], "collected")
        self.assertEqual(result["schema"], {"stamp": "CPUStartQPCTimeInMs", "displayed": "MsUntilDisplayed"})
        chain = result["swapchains"][0]
        self.assertEqual(chain["rows"], 4)
        self.assertEqual(chain["measures"]["display_latency_ms"]["source_column"], "MsUntilDisplayed")
        self.assertEqual(chain["measures"]["display_latency_ms"]["p50"], 4)
        self.assertEqual(chain["measures"]["displayed_duration_ms"]["status"], "unavailable")
        self.assertEqual(chain["display_outcomes"]["known_denominator"], 3)
        self.assertEqual(chain["display_outcomes"]["unknown"], 1)
        self.assertAlmostEqual(chain["display_outcomes"]["not_displayed_fraction"], 1 / 3)
        self.assertEqual(chain["measures"]["display_change_interval_ms"]["p50"], 34)

    def test_null_display_outcome_stays_unknown(self):
        row = self.row(100, displayed=None)
        result = self.parse([row])["swapchains"][0]
        self.assertEqual(result["display_outcomes"]["unknown"], 1)
        self.assertIsNone(result["display_outcomes"]["not_displayed_fraction"])

    def test_paused_and_minimized_do_not_require_frame_emission(self):
        gpu = {
            key: {"instance": {"status": "collected"}}
            for key in ("engine_utilization_percent", "dedicated_allocation_bytes", "shared_allocation_bytes")
        }
        scenarios = [
            dict(scenario=name, gpu=gpu, frames=dict(status=status))
            for name, status in (
                ("paused-full", "unavailable"),
                ("playing-minimized", "unavailable"),
                ("playing-timed-full", "collected"),
            )
        ]
        self.assertTrue(coverage(dict(ui=dict(scenarios=scenarios)))["frames"])


if __name__ == "__main__":
    unittest.main()
