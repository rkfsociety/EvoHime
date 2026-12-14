"""Bounded GitHub Actions cache maintenance for the repository's 10 GiB quota."""

import json
import math
import os
import re
import subprocess
from datetime import datetime, timedelta, timezone

GIB = 1024 ** 3
MAIN = "refs/heads/main"
MAX_DELETIONS = 60
SCCACHE_KEY = re.compile(r"(?:^|[-_/:])sccache(?:$|[-_/:])", re.I)
CORE_KEY = re.compile(r"(?:^|-)rust-(?:windows-core-|linux-core-runtime-)")


def positive_number(value, name, maximum=None):
    number = float(value)
    if not math.isfinite(number) or number <= 0 or (
        maximum is not None and number > maximum
    ):
        raise ValueError(f"Invalid {name}: {value!r}")
    return number


def timestamp(cache):
    return datetime.fromisoformat(
        (cache.get("last_accessed_at") or cache["created_at"]).replace("Z", "+00:00")
    )


def priority(cache, sccache_enabled):
    # First reclaim branch-specific copies, then the disabled compiler-cache
    # experiment. Keep main's Core build caches until other options are exhausted.
    if cache["ref"] != MAIN:
        return 0
    if not sccache_enabled and SCCACHE_KEY.search(cache["key"]):
        return 1
    if CORE_KEY.search(cache["key"]):
        return 3
    return 2


def deletion_plan(caches, now, max_age_hours, budget, sccache_enabled=False):
    """Return a deterministic list of (cache, reason) without mutating inputs."""
    ids = set()
    for cache in caches:
        if (
            type(cache["id"]) is not int
            or cache["id"] <= 0
            or cache["id"] in ids
            or type(cache["size_in_bytes"]) is not int
            or cache["size_in_bytes"] < 0
            or not isinstance(cache["ref"], str)
            or not isinstance(cache["key"], str)
            or timestamp(cache).utcoffset() is None
        ):
            raise ValueError("Invalid or duplicate cache record")
        ids.add(cache["id"])
    total = sum(cache["size_in_bytes"] for cache in caches)
    cutoff = now - timedelta(hours=max_age_hours)
    stale = sorted(
        (cache for cache in caches if timestamp(cache) < cutoff),
        key=lambda cache: (-cache["size_in_bytes"], timestamp(cache), cache["id"]),
    )
    plan = [(cache, "expired") for cache in stale]
    total -= sum(cache["size_in_bytes"] for cache in stale)
    stale_ids = {cache["id"] for cache in stale}

    def budget_order(cache):
        tier = priority(cache, sccache_enabled)
        # Hundreds of compiler-cache entries can accumulate. Reclaim the
        # biggest retired entries first to limit API mutations.
        size_order = -cache["size_in_bytes"] if tier == 1 else 0
        return (tier, size_order, timestamp(cache), cache["id"])

    candidates = sorted(
        (
            cache for cache in caches
            if cache["id"] not in stale_ids and cache["size_in_bytes"] > 0
        ),
        key=budget_order,
    )
    for cache in candidates:
        if total <= budget:
            break
        plan.append((cache, "budget"))
        total -= cache["size_in_bytes"]
    return plan


def list_caches(repository):
    result = subprocess.run(
        [
            "gh", "api", "--paginate",
            f"repos/{repository}/actions/caches?per_page=100",
            "--jq", ".actions_caches[] | @json",
        ],
        capture_output=True, text=True, check=True, timeout=90,
    )
    return [json.loads(line) for line in result.stdout.splitlines() if line.strip()]


def delete_cache(repository, cache_id):
    result = subprocess.run(
        ["gh", "api", "--method", "DELETE", f"repos/{repository}/actions/caches/{cache_id}"],
        capture_output=True, text=True, timeout=15,
    )
    if result.returncode == 0:
        return True
    if re.search(r"\bHTTP\s+404\b|\b404 Not Found\b", result.stderr, re.I):
        # It may have been evicted between the snapshot and deletion.
        return False
    raise RuntimeError(f"Cache deletion failed for id={cache_id}, exit={result.returncode}")


def main():
    repository = os.environ["REPOSITORY"]
    age = positive_number(os.environ.get("MAX_AGE_HOURS") or "168", "max_age_hours")
    budget = int(positive_number(
        os.environ.get("MAX_SIZE_GIB") or "9", "max_size_gib", maximum=10,
    ) * GIB)
    enabled = os.environ.get("CORE_SCCACHE", "").lower() == "true"
    caches = list_caches(repository)
    plan = deletion_plan(caches, datetime.now(timezone.utc), age, budget, enabled)
    total = sum(cache["size_in_bytes"] for cache in caches)
    print(f"Before: {len(caches)} caches, {total / GIB:.3f} GiB; target: {budget / GIB:.3f} GiB", flush=True)
    deleted = missing = 0
    for cache, reason in plan[:MAX_DELETIONS]:
        removed = delete_cache(repository, cache["id"])
        deleted += int(removed)
        missing += int(not removed)
        print(
            f"{reason}: id={cache['id']}, {cache['size_in_bytes'] / GIB:.3f} GiB"
            f", {'deleted' if removed else 'already absent'}",
            flush=True,
        )
    # Refresh the inventory rather than assuming no other runner wrote a cache.
    remaining = list_caches(repository)
    size = sum(cache["size_in_bytes"] for cache in remaining)
    summary = (
        f"Cache quota: {total / GIB:.3f} → {size / GIB:.3f} GiB "
        f"(target {budget / GIB:.3f} GiB); "
        f"deleted {deleted}, already absent {missing}, remaining {len(remaining)}."
    )
    print(summary)
    if len(plan) > MAX_DELETIONS:
        print("::warning::Cache maintenance reached the per-run deletion limit.")
    if size > budget:
        print("::warning::Cache usage is still above target; subsequent maintenance will reclaim more.")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as output:
            output.write(summary + "\n")


if __name__ == "__main__":
    main()
