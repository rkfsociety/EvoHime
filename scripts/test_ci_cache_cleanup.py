"""CI regression checks for cache budget selection; no live deletion."""

import subprocess
import unittest
from datetime import datetime, timedelta, timezone
from unittest.mock import patch

import ci_cache_cleanup as ci

NOW = datetime(2026, 12, 14, tzinfo=timezone.utc)


def cache(cache_id, size, key="other", ref=ci.MAIN, hours=1):
    return {
        "id": cache_id,
        "size_in_bytes": size,
        "key": key,
        "ref": ref,
        "last_accessed_at": (NOW - timedelta(hours=hours)).isoformat(),
    }


class CacheCleanupTests(unittest.TestCase):
    def plan(self, caches, budget, enabled=False):
        return [
            (item["id"], reason)
            for item, reason in ci.deletion_plan(caches, NOW, 168, budget, enabled)
        ]

    def test_expired_entries_even_under_budget(self):
        self.assertEqual(self.plan([cache(1, 10, hours=169), cache(2, 20)], 100), [(1, "expired")])

    def test_exact_budget_preserves_fresh_entries(self):
        self.assertEqual(self.plan([cache(1, 100, hours=168)], 100), [])

    def test_priority_and_largest_retired_compiler_cache_first(self):
        caches = [
            cache(1, 40 * ci.MIB, "v0-rust-rust-windows-core-release-X64", hours=10),
            cache(2, 20 * ci.MIB, "native", hours=8),
            cache(3, 10 * ci.MIB, "sccache-small", hours=9),
            cache(4, 30 * ci.MIB, "/sccache/large"),
            cache(5, 15 * ci.MIB, ref="refs/pull/42/merge"),
        ]
        self.assertEqual(self.plan(caches, 65 * ci.MIB), [(5, "budget"), (4, "budget"), (3, "budget")])
        self.assertEqual(self.plan(caches, 0), [
            (5, "budget"), (4, "budget"), (3, "budget"), (2, "budget"), (1, "budget")
        ])

    def test_tiny_retired_entries_do_not_starve_budget_recovery(self):
        caches = [cache(i, 10, "sccache-small") for i in range(1, 277)]
        caches += [cache(300, 500 * ci.MIB, "native", hours=3),
                   cache(301, 500 * ci.MIB, "v0-rust-rust-windows-core-release-X64")]
        self.assertEqual(self.plan(caches, 501 * ci.MIB), [(300, "budget")])

    def test_older_rust_generation_evicted_before_independent_cache(self):
        old = "v0-rust-android-host-tests-Linux-x64-aaaaaaaa-bbbbbbbb"
        new = "v0-rust-android-host-tests-Linux-x64-cccccccc-bbbbbbbb"
        caches = [cache(1, 500 * ci.MIB, old, hours=3),
                  cache(2, 400 * ci.MIB, new, hours=1),
                  cache(3, 300 * ci.MIB, "native", hours=10)]
        self.assertEqual(ci.older_rust_generations(caches), {1})
        self.assertEqual(self.plan(caches, 700 * ci.MIB), [(1, "budget")])

    @patch.object(ci.subprocess, "run")
    def test_active_build_guard_ignores_only_maintenance_workflows(self, run):
        run.side_effect = [
            subprocess.CompletedProcess([], 0, '{"id":1,"name":"cache cleanup","path":".github/workflows/cache-cleanup.yml"}\n{"id":3,"name":"Actions history cleanup","path":".github/workflows/actions-history-cleanup.yml"}\n', ""),
            subprocess.CompletedProcess([], 0, '{"id":2,"name":"Android APK","path":".github/workflows/android.yml"}\n', ""),
        ]
        self.assertEqual(ci.active_builds("owner/repo")["id"], 2)

    @patch.object(ci.subprocess, "run")
    def test_active_build_guard_does_not_trust_display_name(self, run):
        run.return_value = subprocess.CompletedProcess([], 0, '{"id":4,"name":"Actions history cleanup","path":".github/workflows/other.yml"}\n', "")
        self.assertEqual(ci.active_builds("owner/repo")["id"], 4)

    @patch.object(ci.subprocess, "run")
    def test_active_build_guard_handles_empty_and_fails_closed(self, run):
        run.return_value = subprocess.CompletedProcess([], 0, "", "")
        self.assertIsNone(ci.active_builds("owner/repo"))
        self.assertEqual(run.call_count, len(ci.ACTIVE_STATUSES))
        run.side_effect = subprocess.CalledProcessError(1, ["gh"])
        with self.assertRaises(subprocess.CalledProcessError):
            ci.active_builds("owner/repo")

    def test_active_compiler_cache_uses_normal_lru(self):
        caches = [cache(1, 10, "native", hours=3), cache(2, 10, "sccache-large", hours=1)]
        self.assertEqual(self.plan(caches, 10, enabled=True), [(1, "budget")])

    def test_stale_removal_counts_toward_budget_and_is_not_repeated(self):
        caches = [cache(1, 20, hours=169), cache(2, 30)]
        self.assertEqual(self.plan(caches, 30), [(1, "expired")])

    def test_invalid_records_and_budget_fail_closed(self):
        with self.assertRaises(ValueError):
            self.plan([cache(1, 10), cache(1, 20)], 10)
        with self.assertRaises(ValueError):
            self.plan([cache(1, -1)], 10)
        for value in ("nan", "inf", "0", "11"):
            with self.assertRaises(ValueError):
                ci.positive_number(value, "budget", maximum=10)

    def test_inventory_separates_core_and_retired_cache(self):
        caches = [
            cache(1, 100, "v0-rust-rust-windows-core-release-X64"),
            cache(2, 20, "sccache-small"),
            cache(3, 5, "native"),
            cache(4, 10, ref="refs/pull/42/merge"),
        ]
        self.assertEqual(ci.inventory(caches, False), {
            "other-refs": [1, 10], "retired-sccache": [1, 20],
            "main-other": [1, 5], "main-core": [1, 100],
        })
        self.assertEqual(ci.inventory(caches, True)["main-other"], [2, 25])

    @patch.object(ci, "delete_cache", return_value=True)
    @patch.object(ci.time, "monotonic", side_effect=[0, 1, 121])
    def test_apply_plan_stops_at_time_limit(self, clock, delete):
        plan = [(cache(1, 10), "budget"), (cache(2, 20), "budget")]
        self.assertEqual(ci.apply_plan("owner/repo", plan), (1, 0))
        delete.assert_called_once_with("owner/repo", 1)

    @patch.object(ci, "MAX_DELETIONS", 1)
    @patch.object(ci, "delete_cache", return_value=False)
    @patch.object(ci.time, "monotonic", return_value=0)
    def test_apply_plan_stops_at_count_limit(self, clock, delete):
        plan = [(cache(1, 10), "budget"), (cache(2, 20), "budget")]
        self.assertEqual(ci.apply_plan("owner/repo", plan), (0, 1))
        delete.assert_called_once_with("owner/repo", 1)

    @patch.object(ci.subprocess, "run")
    def test_delete_handles_only_confirmed_missing(self, run):
        run.return_value = subprocess.CompletedProcess([], 1, "", "gh: Not Found (HTTP 404)")
        self.assertFalse(ci.delete_cache("owner/repo", 1))
        run.return_value = subprocess.CompletedProcess([], 1, "", "HTTP 403")
        with self.assertRaises(RuntimeError):
            ci.delete_cache("owner/repo", 1)
        run.return_value = subprocess.CompletedProcess([], 0, "", "")
        self.assertTrue(ci.delete_cache("owner/repo", 1))


if __name__ == "__main__":
    unittest.main()
