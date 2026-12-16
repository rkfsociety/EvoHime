"""Bounded GitHub Actions cache maintenance for the repository's 10 GiB quota."""

import json
import math
import os
import re
import subprocess
import time
from datetime import datetime, timedelta, timezone

MIB = 1024 ** 2
GIB = 1024 ** 3
MAIN = "refs/heads/main"
MAX_DELETIONS = 240
DELETE_WINDOW_SECONDS = 120
SCCACHE_KEY = re.compile(r"(?:^|[-_/:])sccache(?:$|[-_/:])", re.I)
CORE_KEY = re.compile(r"(?:^|-)rust-(?:windows-core-|linux-core-runtime-)")
RUST_GENERATION = re.compile(r"^(v\d+-rust-.+)-[0-9a-f]{8}-[0-9a-f]{8}$")
ACTIVE_STATUSES = ("in_progress", "queued", "waiting", "requested", "pending")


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


def older_rust_generations(caches):
    """Recognize only rust-cache's observed two-hash key format."""
    families = {}
    for cache in caches:
        match = RUST_GENERATION.fullmatch(cache["key"])
        if cache["ref"] == MAIN and match:
            families.setdefault(match[1], []).append(cache)
    older = set()
    for family in families.values():
        newest = max(family, key=lambda cache: (timestamp(cache), cache["id"]))
        older.update(cache["id"] for cache in family if cache["id"] != newest["id"])
    return older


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

    older = older_rust_generations(
        [cache for cache in caches if cache["id"] not in stale_ids]
    )

    def budget_order(cache):
        tier = priority(cache, sccache_enabled)
        size = cache["size_in_bytes"]
        # Do not let hundreds of sub-MiB retired entries consume the entire
        # deletion allowance while main is near its storage quota.
        if tier == 0:
            rank = 0
        elif tier == 1 and size >= MIB:
            rank = 1
        elif tier == 2 and cache["id"] in older:
            rank = 2
        elif tier == 2:
            rank = 3
        elif tier == 1:
            rank = 4
        else:
            rank = 5
        size_order = -size if tier == 1 or rank == 2 else 0
        return (rank, size_order, timestamp(cache), cache["id"])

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


def active_builds(repository):
    """Avoid eviction while another main-branch CI run can still write caches."""
    for status in ACTIVE_STATUSES:
        result = subprocess.run(
            [
                "gh", "api", "--paginate",
                f"repos/{repository}/actions/runs?branch=main&status={status}&per_page=100",
                "--jq", ".workflow_runs[] | {id,name,path} | @json",
            ],
            capture_output=True, text=True, check=True, timeout=15,
        )
        for line in result.stdout.splitlines():
            if line.strip():
                run = json.loads(line)
                if run.get("path") not in {".github/workflows/cache-cleanup.yml", ".github/workflows/actions-history-cleanup.yml"}:
                    return run
    return None


def list_caches(repository):
    result = subprocess.run(
        [
            "gh", "api", "--paginate",
            f"repos/{repository}/actions/caches?per_page=100",
            "--jq", ".actions_caches[] | @json",
        ],
        capture_output=True, text=True, check=True, timeout=45,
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


def inventory(caches, sccache_enabled):
    totals = {"other-refs": [0, 0], "retired-sccache": [0, 0],
              "main-other": [0, 0], "main-core": [0, 0]}
    groups = tuple(totals)
    for cache in caches:
        row = totals[groups[priority(cache, sccache_enabled)]]
        row[0] += 1
        row[1] += cache["size_in_bytes"]
    return totals


def apply_plan(repository, plan):
    """Bound API mutations by both count and elapsed time, without parallel writes."""
    deadline = time.monotonic() + DELETE_WINDOW_SECONDS
    deleted = missing = 0
    for cache, reason in plan[:MAX_DELETIONS]:
        if time.monotonic() >= deadline:
            break
        removed = delete_cache(repository, cache["id"])
        deleted += int(removed)
        missing += int(not removed)
        print(
            f"{reason}: id={cache['id']}, {cache['size_in_bytes'] / GIB:.3f} GiB"
            f", {'deleted' if removed else 'already absent'}",
            flush=True,
        )
    return deleted, missing


def main():
    repository = os.environ["REPOSITORY"]
    age = positive_number(os.environ.get("MAX_AGE_HOURS") or "168", "max_age_hours")
    budget = int(positive_number(
        os.environ.get("MAX_SIZE_GIB") or "9", "max_size_gib", maximum=10,
    ) * GIB)
    enabled = os.environ.get("CORE_SCCACHE", "").lower() == "true"
    active = active_builds(repository)
    if active is not None:
        print(f"Skip cache eviction: main CI run {active['id']} is active.")
        return
    caches = list_caches(repository)
    plan = deletion_plan(caches, datetime.now(timezone.utc), age, budget, enabled)
    total = sum(cache["size_in_bytes"] for cache in caches)
    print(f"Before: {len(caches)} caches, {total / GIB:.3f} GiB; target: {budget / GIB:.3f} GiB", flush=True)
    before = inventory(caches, enabled)
    deleted, missing = apply_plan(repository, plan)
    # Refresh the inventory rather than assuming no other runner wrote a cache.
    remaining = list_caches(repository)
    size = sum(cache["size_in_bytes"] for cache in remaining)
    after = inventory(remaining, enabled)
    summary = (
        f"Cache quota: {total / GIB:.3f} → {size / GIB:.3f} GiB "
        f"(target {budget / GIB:.3f} GiB); "
        f"deleted {deleted}, already absent {missing}, remaining {len(remaining)}."
    )
    lines = [summary, "", "| Cache group | Before | After |",
             "| --- | ---: | ---: |"]
    for group, (count, count_bytes) in before.items():
        new_count, new_bytes = after[group]
        lines.append(
            f"| {group} | {count} / {count_bytes / GIB:.3f} GiB "
            f"| {new_count} / {new_bytes / GIB:.3f} GiB |"
        )
    print(*lines, sep="\n")
    if len(plan) > deleted + missing:
        print("::warning::Cache maintenance reached the count or elapsed-time limit.")
    if size > budget:
        print("::warning::Cache usage is still above target; subsequent maintenance will reclaim more.")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as output:
            output.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
