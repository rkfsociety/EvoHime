"""CI-only regression checks using synthetic Jobs API and rust-cache data."""

import io
import json
import unittest
import zipfile
from unittest.mock import patch

import ci_performance as ci

RUN = {
    "id": 20,
    "head_sha": "abc",
    "run_started_at": "2026-12-12T10:00:00Z",
    "run_attempt": 1,
    "workflow_id": 7,
    "head_branch": "main",
    "event": "workflow_dispatch",
}


def job(name, start, end):
    return {
        "id": start,
        "name": name,
        "conclusion": "success",
        "steps": [],
        "created_at": RUN["run_started_at"],
        "started_at": f"2026-12-12T10:00:{start:02}Z",
        "completed_at": f"2026-12-12T10:00:{end:02}Z",
    }


class PerformanceTests(unittest.TestCase):
    def test_parallel_time_excludes_reporting_and_skipped_jobs(self):
        data = ci.metrics(
            RUN,
            [
                job("test", 3, 30),
                job("build", 5, 35),
                job("performance / CI performance", 36, 59),
                dict(job("publish", 40, 50), conclusion="skipped"),
            ],
        )
        self.assertEqual((data["seconds"], data["runner"]), (35, 57))
        self.assertEqual(data["jobs"][0]["wait"], 3)

    def test_history_filters_retries_and_newer_runs(self):
        old = dict(RUN, id=10, updated_at="2026-12-11T10:00:00Z")
        runs = [dict(old, id=21), dict(old, id=15, run_attempt=2), old]
        with (
            patch.object(ci, "api", return_value={"workflow_runs": runs}),
            patch.object(ci, "measure", return_value=old),
        ):
            self.assertEqual(ci.history(RUN), [old])
            self.assertEqual(ci.history(dict(RUN, run_attempt=2)), [])

    def test_baseline_matches_job_names_and_handles_missing_values(self):
        data = ci.metrics(RUN, [job("build", 2, 30), job("new", 3, 5)])
        prior = [ci.metrics(RUN, [job("build", 2, end)]) for end in (10, 34, 24)]
        with patch.object(ci, "artifacts", return_value=[]):
            ci.module_report(data, prior)
        self.assertEqual(data["median"], 24)
        self.assertEqual(data["jobs"][0]["median"], 22)
        self.assertIsNone(data["jobs"][1]["median"])
        self.assertIn("🟠 +25.0%", "\n".join(ci.render(data, "url")))
        self.assertEqual(ci.change(10, 0), "—")

    def test_cache_and_compilation_markers(self):
        raw = (
            b'00Z Restored from cache key "key" full match: true.\n'
            b"01Z Cache Size: ~1 MB (1234567 B)\n"
            b"02Z \x1b[92m   Compiling\x1b[0m demo v1.2.3\n"
        )
        self.assertEqual(
            ci.rust_stats(raw), {"sccache": None, "cache": "HIT", "bytes": 1234567, "compilations": 1, "conflict": False}
        )
        self.assertEqual(ci.rust_stats(raw.replace(b"true", b"false"))["cache"], "PARTIAL")
        self.assertEqual(ci.rust_stats(b"00Z No cache found.")["cache"], "MISS")
        self.assertEqual(ci.rust_stats(b"")["cache"], "?")
        self.assertTrue(ci.rust_stats(b"Unable to reserve cache")["conflict"])

    def test_sccache_counters_distinguish_missing_and_zero(self):
        raw = b"00Z Compile requests 12\n01Z Cache hits 8\n02Z Cache misses 4\n03Z Cache errors 0\n"
        self.assertEqual(ci.rust_stats(raw)["sccache"], {
            "requests": 12, "hits": 8, "misses": 4, "errors": 0,
        })
        self.assertIsNone(ci.rust_stats(b"")["sccache"])

    def test_router_falls_back_to_jobs_without_artifact(self):
        run = dict(RUN, conclusion="success")
        data = ci.metrics(run, [job("compile", 2, 32)])
        with (
            patch.dict(ci.os.environ, GITHUB_SHA="abc"),
            patch.object(ci, "api", return_value=run),
            patch.object(ci, "artifacts", return_value=[]),
            patch.object(ci, "measure", return_value=data),
        ):
            child = ci.child_report(("core", "20"))
        report = dict(data, children=[child], missing=[21])
        summary = "\n".join(ci.render(report, "url"))
        self.assertIn("[core](url/20)", summary)
        self.assertIn("0:30 · core · compile", summary)
        self.assertIn("Нет данных по запускам: 21", summary)

    def test_router_rejects_other_attempt(self):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as archive:
            archive.writestr("ci-performance.json", json.dumps({"id": 20, "sha": "abc", "attempt": 1}))
        with self.assertRaises(ValueError):
            ci.read_report(buf.getvalue(), dict(RUN, run_attempt=2))


if __name__ == "__main__":
    unittest.main()
