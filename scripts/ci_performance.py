"""Read-only GitHub Actions telemetry. Never copy raw build logs into reports."""

import io
import json
import os
import re
import subprocess
import zipfile
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path
from statistics import median
from urllib.parse import urlencode


def api(path, binary=False):
    result = subprocess.run(
        ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}"],
        capture_output=True,
        timeout=20,
        check=True,
    )
    return result.stdout if binary else json.loads(result.stdout)


def optional(function, *args):
    try:
        return function(*args)
    except (subprocess.SubprocessError, ValueError, KeyError, zipfile.BadZipFile) as exc:
        # Never print API bodies, log fragments or signed download URLs.
        print(f"::warning::CI performance: {function.__name__} ({type(exc).__name__})")
        return None


def seconds(start, end):
    return int((datetime.fromisoformat(end) - datetime.fromisoformat(start)).total_seconds())


def duration(value):
    if value is None:
        return "—"
    minutes, rest = divmod(round(value), 60)
    return f"{minutes}:{rest:02d}"


def change(value, baseline):
    if not baseline or value is None:
        return "—"
    delta = 100 * (value - baseline) / baseline
    icon = "🔴" if delta >= 50 else "🟠" if delta >= 25 else "🟡" if delta >= 10 else "🟢"
    return f"{icon} {delta:+.1f}%"


def metrics(run, jobs):
    rows = []
    for job in jobs:
        if (
            job["name"].split(" / ")[-1] == "CI performance"
            or job["conclusion"] == "skipped"
            or not job["completed_at"]
            or not job["started_at"]
        ):
            continue
        steps = [
            {"name": step["name"], "seconds": seconds(step["started_at"], step["completed_at"])}
            for step in job["steps"]
            if step["conclusion"] != "skipped" and step["started_at"] and step["completed_at"]
        ]
        rows.append(
            {
                "id": job["id"],
                "name": job["name"],
                "result": job["conclusion"],
                "seconds": seconds(job["started_at"], job["completed_at"]),
                "wait": seconds(job["created_at"], job["started_at"]),
                "end": job["completed_at"],
                "steps": steps,
            }
        )
    if not rows:
        raise ValueError("No completed jobs")
    return {
        "id": run["id"],
        "sha": run["head_sha"],
        "attempt": run["run_attempt"],
        "seconds": seconds(run["run_started_at"], max(row["end"] for row in rows)),
        "runner": sum(row["seconds"] for row in rows),
        "queue_total": sum(row["wait"] for row in rows),
        "queue_max": max(row["wait"] for row in rows),
        "jobs": rows,
    }


def measure(run):
    path = f"runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100"
    return metrics(run, api(path)["jobs"])


def history(run):
    # A retry can run only the failed jobs, so its elapsed time is not comparable.
    if run["run_attempt"] != 1:
        return []
    query = urlencode(
        {"branch": run["head_branch"], "event": run["event"], "status": "success", "per_page": 20}
    )
    runs = api(f"workflows/{run['workflow_id']}/runs?{query}")["workflow_runs"]
    previous = [
        item
        for item in runs
        if item["id"] < run["id"] and item["run_attempt"] == 1 and item["updated_at"] <= run["run_started_at"]
    ][:10]
    with ThreadPoolExecutor(3) as pool:
        return [item for item in pool.map(lambda r: optional(measure, r), previous) if item]


def rust_stats(raw):
    text = re.sub(rb"\x1b\[[0-9;]*m", b"", raw)
    match = re.search(rb"Restored from cache key .*?full match: (true|false)", text)
    if match:
        state = "HIT" if match[1] == b"true" else "PARTIAL"
    elif re.search(rb"(?m)^\S+Z No cache found\.", text):
        state = "MISS"
    else:
        state = "?"
    size = re.search(rb"Cache Size: .*?\((\d+) B\)", text)
    compiler = {}
    for label, key in (("Compile requests", "requests"), ("Cache hits", "hits"), ("Cache misses", "misses"), ("Cache errors", "errors"), ("Non-cacheable calls", "non_cacheable")):
        value = re.search(rb"(?m)^\S+Z\s+" + label.encode() + rb"\s+(\d+)\s*$", text)
        if value:
            compiler[key] = int(value[1])
    return {
        "sccache": compiler or None,
        "cache": state,
        "bytes": int(size[1]) if size else None,
        "compilations": len(re.findall(rb"(?m)^\S+Z\s+Compiling \S+ v\d", text)),
        "conflict": b"Unable to reserve cache" in text,
    }


def rust_log(job_id):
    return rust_stats(api(f"jobs/{job_id}/logs", binary=True))


def artifacts(run_id):
    return api(f"runs/{run_id}/artifacts?per_page=100")["artifacts"]


def module_report(report, previous):
    report["history"] = [{k: item[k] for k in ("id", "sha", "seconds")} for item in previous]
    report["median"] = median(item["seconds"] for item in previous) if previous else None
    files = optional(artifacts, report["id"])
    report["artifact_bytes"] = (
        None
        if files is None
        else sum(f["size_in_bytes"] for f in files if not f["name"].startswith("ci-performance-"))
    )
    cached = []
    for job in report["jobs"]:
        values = [j["seconds"] for item in previous for j in item["jobs"] if j["name"] == job["name"]]
        job["median"] = median(values) if values else None
        for step in job["steps"]:
            if step["name"] in ("Cache Rust build", "Run Swatinem/rust-cache@v2"):
                job["cache_seconds"] = step["seconds"]
                cached.append(job)
                break
    with ThreadPoolExecutor(3) as pool:
        results = pool.map(lambda j: optional(rust_log, j["id"]), cached)
        for job, stats in zip(cached, results):
            job["rust"] = stats


def read_report(data, run):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        info = archive.getinfo("ci-performance.json")
        if info.file_size > 1024 * 1024:
            raise ValueError("Oversized report")
        report = json.loads(archive.read(info))
    if (
        report["id"] != run["id"]
        or report["attempt"] != run["run_attempt"]
        or report["sha"] != run["head_sha"]
    ):
        raise ValueError("Wrong run")
    return report


def download_report(run):
    for item in artifacts(run["id"]):
        if item["name"] == f"ci-performance-{run['run_attempt']}" and not item["expired"]:
            return read_report(api(f"artifacts/{item['id']}/zip", binary=True), run)
    return None


def child_report(entry):
    name, run_id = entry
    run = api(f"runs/{int(run_id)}")
    if run["head_sha"] != os.environ["GITHUB_SHA"]:
        raise ValueError("Wrong revision")
    data = None if name == "compatible-manifest" else optional(download_report, run)
    if data is None:
        data = measure(run)
    return dict(data, name=name, result=run["conclusion"])


def mib(size):
    return "—" if size is None else f"{size / 1048576:.1f} МиБ"


def label(name):
    return re.sub(r"[^\w ./:()—-]", " ", name)[:100]


def trend(values):
    peak = max(values) or 1
    return "".join("▁▂▃▄▅▆▇█"[round(7 * value / peak)] for value in values)


def render(report, url):
    lines = [
        "## Производительность CI",
        "",
        (
            f"**До завершения основных заданий — {duration(report['seconds'])}** "
            f"· сумма времени заданий — {duration(report['runner'])} · мин:с"
        ),
        "",
    ]
    if report["attempt"] > 1:
        lines += ["Повторный запуск. Показаны только задания этой попытки.", ""]
    if "children" in report:
        rows = report["children"]
        lines += [
            "Сумма выше относится к Router и включает ожидание дочерних запусков.",
            f"Дочерние задания отдельно — {duration(sum(r['runner'] for r in rows))}.",
            "",
        ]
        lines += ["### Самое долгое ожидание runner", ""]
        queued = sorted(((j["wait"], r["name"], j["name"]) for r in rows for j in r["jobs"]), reverse=True)
        for elapsed, name, job in queued[:5]:
            lines.append(f"- {duration(elapsed)} · {label(name)} · {label(job)}")
        lines.append("")
        title = "Модуль"
    else:
        rows = report["jobs"]
        title = "Задание"
        baseline = report["median"]
        lines += [
            (
                f"Медиана ({len(report['history'])} успешных запусков) — {duration(baseline)} "
                f"{change(report['seconds'], baseline)} · артефакты — {mib(report['artifact_bytes'])}"
            ),
            "",
        ]
        if report["history"]:
            values = [h["seconds"] for h in reversed(report["history"])] + [report["seconds"]]
            lines += [
                f"Время до текущей сборки включительно · `{trend(values)}`",
                "",
                "История от старых к новым · "
                + " → ".join(
                    f"[{duration(h['seconds'])}]({url}/{h['id']})" for h in reversed(report["history"])
                ),
                "",
            ]
    lines += [
        f"| {title} | Итог | Время | Медиана | Изменение | "
        + ("Сумма заданий |" if title == "Модуль" else "До старта |"),
        "|---|---|---:|---:|---:|---:|",
    ]
    for row in sorted(rows, key=lambda r: -r["seconds"]):
        link = f"{url}/{row['id']}" if title == "Модуль" else f"{url}/{report['id']}/job/{row['id']}"
        base = row.get("median") if row["result"] == "success" else None
        lines.append(
            f"| [{label(row['name'])}]({link}) | {row['result']} | {duration(row['seconds'])} "
            f"| {duration(base)} | {change(row['seconds'], base)} | {duration(row.get('runner', row.get('wait')))} |"
        )
    lines += ["", "🟡 от +10% · 🟠 от +25% · 🔴 от +50% · — нет данных", ""]
    if "children" in report:
        longest = sorted(
            ((j["seconds"], r["name"], j["name"]) for r in rows for j in r["jobs"]), reverse=True
        )
        lines += ["### Самые долгие задания модулей", ""]
        for elapsed, name, job in longest[:5]:
            lines.append(f"- {duration(elapsed)} · {label(name)} · {label(job)}")
        if report["missing"]:
            lines.append("Нет данных по запускам: " + ", ".join(map(str, report["missing"])))
        return lines
    steps = [(s["seconds"], j["name"], s["name"]) for j in rows for s in j["steps"] if s["seconds"]]
    lines += ["### Самые долгие шаги", ""]
    for elapsed, job, step in sorted(steps, reverse=True)[:5]:
        lines.append(f"- {duration(elapsed)} · {label(job)} · {label(step)}")
    cached = [j for j in rows if "cache_seconds" in j]
    if cached:
        lines += [
            "",
            "### Rust",
            "",
            "| Задание | Кэш | Размер | Шаг кэша | Компиляций |",
            "|---|---|---:|---:|---:|",
        ]
        for job in cached:
            rust = job["rust"] or {}
            warning = " ⚠️ конфликт записи" if rust.get("conflict") else ""
            lines.append(
                f"| {label(job['name'])} | {rust.get('cache', '?')}{warning} | {mib(rust.get('bytes'))} "
                f"| {duration(job['cache_seconds'])} | {rust.get('compilations', '—')} |"
            )
        for job in cached:
            compiler = (job["rust"] or {}).get("sccache")
            if compiler:
                lines.append(f"- sccache · {label(job['name'])}: " + ", ".join(f"{key}={value}" for key, value in compiler.items()))
        states = [(j["rust"] or {}).get("cache") for j in cached]
        known = sum(s in ("HIT", "PARTIAL", "MISS") for s in states)
        if known:
            lines += [
                "",
                (
                    f"Точные совпадения среди известных — {states.count('HIT')}/{known} "
                    f"({states.count('HIT') / known:.0%}). PARTIAL — запасной ключ. ? — нет данных."
                ),
            ]
    return lines


def main():
    run = api(f"runs/{os.environ['GITHUB_RUN_ID']}")
    report = measure(run)
    if "CI_CHILDREN" in os.environ:
        children = json.loads(os.environ["CI_CHILDREN"])
        with ThreadPoolExecutor(4) as pool:
            results = list(pool.map(lambda pair: optional(child_report, pair), children.items()))
        report["children"] = [r for r in results if r]
        report["missing"] = [int(i) for i, r in zip(children.values(), results) if not r]
    else:
        complete = all(job["result"] == "success" for job in report["jobs"])
        module_report(report, (optional(history, run) or []) if complete else [])
    url = f"{os.environ['GITHUB_SERVER_URL']}/{os.environ['GITHUB_REPOSITORY']}/actions/runs"
    Path("ci-performance.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        print(*render(report, url), sep="\n", file=summary)


if __name__ == "__main__":
    main()
