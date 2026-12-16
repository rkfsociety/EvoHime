"""Conservative retention for completed GitHub Actions runs.

Never delete current runs, the latest five per workflow, the last success,
runs referenced by documentation, or runs with unexpired artifacts.
"""
import collections
import datetime as dt
import json
import os
from pathlib import Path
import re
import time
import urllib.error
import urllib.parse
import urllib.request

UTC = dt.timezone.utc
REPO = os.environ.get("GITHUB_REPOSITORY", "")
ROOT = f"https://api.github.com/repos/{REPO}"
MAX_DELETE = 300


def stamp(value):
    return value.strftime("%Y-%m-%dT%H:%M:%SZ")


def parse(value):
    return dt.datetime.fromisoformat(value.replace("Z", "+00:00"))


def api(path, method="GET", **params):
    url = ROOT + path
    if params:
        url += "?" + urllib.parse.urlencode(params)
    req = urllib.request.Request(
        url, method=method,
        headers={"Authorization": "Bearer " + os.environ["GH_TOKEN"],
                 "Accept": "application/vnd.github+json",
                 "X-GitHub-Api-Version": "2022-11-28",
                 "User-Agent": "EvoHime-actions-retention"},
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as response:
            remaining = int(response.headers.get("X-RateLimit-Remaining", "1000"))
            if remaining < 50:
                raise RuntimeError("API budget nearly exhausted; stopping safely")
            body = response.read()
            return json.loads(body) if body else None
    except urllib.error.HTTPError as error:
        if error.code == 404 and method == "DELETE":
            return None
        raise


def pages(path, key, **params):
    page = 1
    while True:
        batch = api(path, per_page=100, page=page, **params)[key]
        yield from batch
        if len(batch) < 100:
            return
        page += 1


def runs_between(start, end):
    # Filtered run searches are capped at 1,000; split dense windows.
    query = {"created": f"{stamp(start)}..{stamp(end)}"}
    first = api("/actions/runs", per_page=100, page=1, **query)
    if first["total_count"] >= 1000:
        if (end - start).total_seconds() <= 1:
            raise RuntimeError("Too many runs in a one-second window")
        middle = start + dt.timedelta(seconds=int((end - start).total_seconds()) // 2)
        yield from runs_between(start, middle)
        yield from runs_between(middle + dt.timedelta(seconds=1), end)
        return
    batch = first["workflow_runs"]
    yield from batch
    for page in range(2, (first["total_count"] + 99) // 100 + 1):
        yield from api("/actions/runs", per_page=100, page=page, **query)["workflow_runs"]


def protected_runs(runs, artifact_ids, evidence_ids):
    protected = set(artifact_ids) | set(evidence_ids)
    counts = collections.Counter()
    successes = set()
    for run in sorted(runs, key=lambda r: (r["created_at"], r["id"]), reverse=True):
        workflow = run["workflow_id"]
        if counts[workflow] < 5:
            protected.add(run["id"])
            counts[workflow] += 1
        if run["conclusion"] == "success" and workflow not in successes:
            protected.add(run["id"])
            successes.add(workflow)
    return protected


def eligible(run, cutoff, protected):
    return (run["id"] not in protected and run["status"] == "completed"
            and parse(run["created_at"]) < cutoff
            and parse(run["updated_at"]) < cutoff)


def evidence_ids():
    paths = list(Path("docs").rglob("*.md")) + list(Path(".").glob("*.md"))
    if not Path("docs/release-evidence.md").is_file():
        raise RuntimeError("Release evidence is missing; refusing deletion")
    ids = set()
    for path in paths:
        ids.update(int(value) for value in re.findall(
            r"/actions/runs/(\d+)", path.read_text(encoding="utf-8")))
    return ids


def main():
    if REPO.lower() != "rkfsociety/evohime":
        raise RuntimeError("Retention is restricted to the canonical repository")
    now = dt.datetime.now(UTC).replace(microsecond=0)
    cutoff = now - dt.timedelta(days=7)
    created = parse(api("")["created_at"]).replace(microsecond=0)
    runs = {}
    start = created
    while start <= now:
        end = min(start + dt.timedelta(days=30) - dt.timedelta(seconds=1), now)
        for run in runs_between(start, end):
            runs[run["id"]] = run
        start = end + dt.timedelta(seconds=1)
    artifacts = set()
    for artifact in pages("/actions/artifacts", "artifacts"):
        if not artifact["expired"]:
            workflow_run = artifact.get("workflow_run")
            if not workflow_run or not workflow_run.get("id"):
                raise RuntimeError("Cannot identify owner of a live artifact")
            artifacts.add(workflow_run["id"])
    protected = protected_runs(runs.values(), artifacts, evidence_ids())
    candidates = sorted(
        (r for r in runs.values() if eligible(r, cutoff, protected)),
        key=lambda r: (r["created_at"], r["id"]),
    )
    dry_run = os.environ.get("DRY_RUN", "false").lower() == "true"
    deleted = 0
    print(f"Scanned {len(runs)} runs; protected {len(protected)} IDs; "
          f"{len(candidates)} eligible; dry run={dry_run}", flush=True)
    for run in candidates[:MAX_DELETE]:
        if dry_run:
            break
        # A run could have been rerun since the listing. Recheck before deletion.
        current = api(f"/actions/runs/{run['id']}")
        if not eligible(current, cutoff, protected):
            continue
        if any(not a["expired"] for a in pages(
                f"/actions/runs/{run['id']}/artifacts", "artifacts")):
            continue
        api(f"/actions/runs/{run['id']}", method="DELETE")
        deleted += 1
        time.sleep(2)
    summary = (f"Scanned: {len(runs)}; eligible: {len(candidates)}; "
               f"deleted: {deleted}; dry run: {dry_run}.")
    print(summary)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as out:
        out.write("## Actions history retention\n\n" + summary + "\n")


if __name__ == "__main__":
    main()
