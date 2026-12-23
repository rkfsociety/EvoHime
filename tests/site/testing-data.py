"""Validate the public testing history before publishing Pages."""
import json
import math
import re
from datetime import date
from pathlib import Path

root = Path(__file__).resolve().parents[2]
data = json.loads((root / "site/development/testing.json").read_text())
metrics = set("totalTokens inputTokens outputTokens cachedTokens cacheHits durationSeconds modelRequests toolCalls errors loops recoveries completedTasks failedTasks activeAgents updateChecks updateFailures".split())
assert data["schemaVersion"] == 1
for group in ("runs", "issues"):
    ids = [item["id"] for item in data[group]]
    assert all(isinstance(i, str) and i for i in ids) and len(ids) == len(set(ids))
    for item in data[group]:
        source = item["source"]
        assert re.fullmatch(r"docs/[a-zA-Z0-9_/-]+\.md", source) and "//" not in source
        assert (root / source).is_file(), source
        for field in (("note",) if group == "runs" else ("title", "note")):
            assert all(isinstance(item[field][lang], str) and item[field][lang].strip() for lang in ("ru", "en"))
        if group == "runs":
            date.fromisoformat(item["date"])
            assert item["phase"] in ("before", "after", "unknown")
            assert item["outcome"] in ("success", "failed", "partial", "no_changes", "unknown")
            assert item["component"] in (None, "core", "agents", "hive", "installer", "updater", "ui")
            assert all(k in metrics and type(v) in (int, float) and math.isfinite(v) and v >= 0 for k, v in item["metrics"].items())
        else:
            assert item["area"] in ("core", "agents", "hive", "installer", "updater", "ui")
            assert item["status"] in ("open", "partial", "resolved")
            assert item["history"] and item["history"][-1]["status"] == item["status"]
            dates = [date.fromisoformat(entry["date"]) for entry in item["history"]]
            assert dates == sorted(dates)
            assert all(entry["status"] in ("open", "partial", "resolved") for entry in item["history"])
