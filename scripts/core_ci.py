"""Core CI cache identity and one-build, two-shard libtest delivery.

The checked-out starter and harness artifact are trusted only for this run/SHA.
No test execution or module publication is skipped by this helper.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
PACKAGE_DIR = ROOT / "crates" / "evohime-core"
ARTIFACT = ROOT / "core-unit-harness"
HEAVY_FILTERS = ("ipc_bridge::", "tool_simulation_runtime::")
SHARD_ARGS = {
    "heavy": list(HEAVY_FILTERS),
    "rest": [arg for name in HEAVY_FILTERS for arg in ("--skip", name)],
}
TEST_LINE = re.compile(r"^(.+): (test|benchmark)$")
RESULT_LINE = re.compile(
    r"^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"(\d+) measured; (\d+) filtered out;"
)


def local_dependencies(lock):
    packages = {}
    for package in lock["package"]:
        if "source" not in package:
            name = package["name"]
            if name in packages:
                raise ValueError(f"duplicate local package: {name}")
            packages[name] = package
    todo, seen = ["evohime-core"], set()
    while todo:
        name = todo.pop()
        if name in seen:
            continue
        if name not in packages:
            raise ValueError(f"missing local package: {name}")
        seen.add(name)
        for dependency in packages[name].get("dependencies", []):
            child = dependency.split()[0]
            if child in packages:
                todo.append(child)
    return seen


def dependency_packages(root=ROOT):
    with (root / "Cargo.lock").open("rb") as f:
        names = local_dependencies(tomllib.load(f))
    dirs = {}
    for manifest in sorted((root / "crates").glob("*/Cargo.toml")):
        with manifest.open("rb") as f:
            name = tomllib.load(f)["package"]["name"]
        if name in names:
            if name in dirs:
                raise ValueError(f"duplicate manifest: {name}")
            dirs[name] = manifest.parent.relative_to(root).as_posix()
    if names != set(dirs):
        raise ValueError(f"unmapped local dependency: {sorted(names - set(dirs))}")
    return dirs


# Shared compile-time inputs are deliberately conservative. In particular,
# evohime-receipts/build.rs reads contracts/receipts/v1/limits.json; omitting
# contracts would reuse the wrong generated constants on an exact cache hit.
# Release, packaging and maintenance scripts are not compilation inputs for
# these dependencies. Keep the two scripts which define the cache contract.
CACHE_SHARED_INPUTS = (
    "Cargo.toml", "Cargo.lock", ".cargo", "assets", "tests", "contracts",
    "scripts/core_ci.py", "scripts/test_core_ci.py",
)


def cache_input_paths(dirs):
    # Core itself is always rebuilt, even on an exact dependency cache hit.
    return sorted({path for name, path in dirs.items() if name != "evohime-core"}
                  | set(CACHE_SHARED_INPUTS))


def cache_key(root=ROOT):
    dirs = dependency_packages(root)
    records = subprocess.check_output(
        ["git", "ls-files", "-s", "-z", "--", *cache_input_paths(dirs)], cwd=root
    )
    if not records:
        raise ValueError("empty tracked dependency inventory")
    key = hashlib.sha256(records).hexdigest()
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as f:
        f.write(f"key={key}\n")
    print(f"Core cache: {len(dirs) - 1} local dependency packages; key {key[:12]}")


def clean_command(names, profile):
    """Select the actual Cargo output profile instead of its default debug one."""
    if profile not in {"debug", "release"} or not names:
        raise ValueError("unsupported or empty cache clean request")
    command = ["cargo", "clean", "--locked"]
    command.extend(["--release"] if profile == "release" else ["--profile", "dev"])
    for name in names:
        command.extend(["-p", name])
    return command


def clean(all_local, profile):
    # The cache can restore an older source generation. Rebuild every local
    # package on a partial/missing hit, and always rebuild Core even on a hit.
    names = sorted(dependency_packages()) if all_local else ["evohime-core"]
    subprocess.run(clean_command(names, profile), cwd=ROOT, check=True)
    assert_cleaned(ROOT, profile, names)


def profile_directories(root, profile):
    if profile not in {"debug", "release"}:
        raise ValueError("unsupported cache profile")
    target = root / "target"
    return [target / profile, *sorted(target.glob(f"*/{profile}"))]


def cache_inventory(root, profile, names):
    """Measure restored workspace artifacts without changing them or their timestamps."""
    profiles = profile_directories(root, profile)
    result = {}
    for name in sorted(names):
        crate = name.replace("-", "_")
        fingerprints = sum(
            sum(p.is_dir() for p in (directory / ".fingerprint").glob(name + "-*"))
            for directory in profiles
        )
        libraries = sum(
            sum(p.is_file() for p in (directory / "deps").glob(f"lib{crate}-*.rlib"))
            + sum(p.is_file() for p in (directory / "deps").glob(f"lib{crate}-*.rmeta"))
            for directory in profiles
        )
        # Cargo's current unit-based layout groups outputs and fingerprints
        # under build/<package>/<hash>/ instead of flattening them under deps.
        # Count actual library artifacts in either layout without touching mtime.
        for directory in profiles:
            for unit in (directory / "build" / name).glob("*"):
                if not unit.is_dir():
                    continue
                fingerprints += int((unit / "fingerprint").is_dir())
                if (unit / "out").is_dir():
                    libraries += sum(p.is_file() for p in (unit / "out").glob("*.rlib"))
                    libraries += sum(p.is_file() for p in (unit / "out").glob("*.rmeta"))
        result[name] = {"fingerprints": fingerprints, "libraries": libraries}
    return result


def core_executables(root, profile):
    """Find Core binaries in the flat and unit-based Cargo output layouts."""
    executable = re.compile(r"evohime[-_]core(?:-[0-9a-f]+)?\.exe")
    outputs = []
    for directory in profile_directories(root, profile):
        paths = [directory, directory / "deps"]
        for unit in (directory / "build" / "evohime-core").glob("*"):
            if unit.is_dir():
                paths.extend([unit, unit / "out"])
        for path in paths:
            outputs.extend(p for p in path.glob("*.exe")
                           if p.is_file() and executable.fullmatch(p.name))
    return outputs


def assert_cleaned(root, profile, names):
    """Fail closed if selected local compilation outputs survive Cargo clean."""
    remaining = cache_inventory(root, profile, names)
    stale = sorted(name for name, result in remaining.items() if result["libraries"])
    if "evohime-core" in names and core_executables(root, profile):
        if "evohime-core" not in stale:
            stale.append("evohime-core")
    if stale:
        raise ValueError(f"stale {profile} local build outputs after clean: {', '.join(stale)}")
    print(f"Core cache clean verified ({profile}): {len(names)} local packages")


def cache_probe(profile, stage):
    names = dependency_packages()
    result = cache_inventory(ROOT, profile, names)
    dependencies = [v for k, v in result.items() if k != "evohime-core"]
    present = sum(bool(v["fingerprints"] and v["libraries"]) for v in dependencies)
    print(f"Core cache probe {stage}/{profile}: {present}/{len(dependencies)} local dependencies with fingerprints and libraries")
    print(json.dumps(result, sort_keys=True))


def inventory(lines):
    names = []
    for line in lines:
        match = TEST_LINE.fullmatch(line.strip())
        if match:
            # The existing lib harness contains tests only. A future benchmark
            # must be accounted for explicitly, never silently dropped.
            if match[2] != "test":
                raise ValueError("unexpected benchmark in Core unit harness")
            names.append(match[1])
    if not names or len(names) != len(set(names)):
        raise ValueError("empty or duplicate Core test inventory")
    return sorted(names)


def expected_shard(names, shard):
    if shard not in SHARD_ARGS:
        raise ValueError("unknown Core shard")
    return [
        name for name in names
        if any(prefix in name for prefix in HEAVY_FILTERS) == (shard == "heavy")
    ]


def assert_partition(full, heavy, rest):
    if not heavy or not rest:
        raise ValueError("empty Core unit shard")
    if len(heavy) + len(rest) != len(full) or set(heavy) & set(rest):
        raise ValueError("Core unit shards overlap or have incomplete coverage")
    if sorted(heavy + rest) != full:
        raise ValueError("Core unit shards do not cover the full inventory")


def read_inventory(executable, args=()):
    output = subprocess.check_output(
        [str(executable), "--list", "--format", "terse", *args],
        cwd=PACKAGE_DIR, text=True, encoding="utf-8", timeout=60,
    )
    return inventory(output.splitlines())


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def find_executable(records):
    candidates = []
    for record in records:
        if (
            record.get("reason") == "compiler-artifact"
            and record.get("target", {}).get("name") == "evohime_core"
            and "lib" in record.get("target", {}).get("kind", [])
            and record.get("profile", {}).get("test") is True
            and record.get("executable")
        ):
            candidates.append(record["executable"])
    if len(candidates) != 1:
        raise ValueError("expected exactly one Core library test executable")
    return candidates[0]


def relative_harness_path(executable, roots):
    for root in roots:
        if root and executable.is_relative_to(root):
            relative = executable.relative_to(root).as_posix()
            return validate_harness_path(relative)
    raise ValueError("Core harness is outside Cargo's reported build directories")


def validate_harness_path(relative):
    # Cargo's build-dir layout is not a stable interface. Use the actual
    # compiler-artifact path, never guess target/debug/deps. Reject any path
    # that could escape the receiving runner's target directory.
    if not isinstance(relative, str):
        raise ValueError("unexpected Core harness artifact path")
    path = PurePosixPath(relative)
    if (
        "\\" in relative
        or ":" in relative
        or path.is_absolute()
        or not path.parts
        or ".." in path.parts
        or not re.fullmatch(r"evohime_core(?:-[0-9a-f]+)?\.exe", path.name)
    ):
        raise ValueError("unexpected Core harness artifact path")
    return path.as_posix()


def build():
    command = [
        "cargo", "test", "--locked", "--no-run", "--lib", "--verbose",
        "-p", "evohime-core", "--message-format=json-render-diagnostics",
    ]
    completed = subprocess.run(
        command, cwd=ROOT, stdout=subprocess.PIPE,
        text=True, encoding="utf-8", check=True,
    )
    records = [json.loads(line) for line in completed.stdout.splitlines() if line.strip()]
    exe = Path(find_executable(records)).resolve(strict=True)
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=ROOT, text=True, encoding="utf-8",
    ))
    roots = [
        Path(metadata[name]).resolve()
        for name in ("target_directory", "build_directory") if metadata.get(name)
    ]
    relative = relative_harness_path(exe, roots)
    print(f"Core harness from Cargo artifact: {relative}")
    full = read_inventory(exe)
    shards = {name: read_inventory(exe, args) for name, args in SHARD_ARGS.items()}
    for name, names in shards.items():
        if names != expected_shard(full, name):
            raise ValueError(f"unexpected test filter result for {name}")
    assert_partition(full, shards["heavy"], shards["rest"])
    ARTIFACT.mkdir(exist_ok=True)
    target = ARTIFACT / exe.name
    shutil.copyfile(exe, target)
    manifest = {
        "sha": os.environ["GITHUB_SHA"],
        "run_id": os.environ["GITHUB_RUN_ID"],
        "executable": exe.name,
        "relative_path": relative,
        "sha256": digest(target),
        "full": full,
        "shards": shards,
    }
    (ARTIFACT / "manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )
    print(f"Built one Core unit harness: {len(full)} tests, "
          f"heavy={len(shards['heavy'])}, rest={len(shards['rest'])}")


def verify_result(lines, expected, total):
    matches = [RESULT_LINE.match(line.strip()) for line in lines]
    matches = [match for match in matches if match]
    if len(matches) != 1:
        raise ValueError("missing or duplicate Core libtest summary")
    passed, failed, ignored, measured, filtered = map(int, matches[0].groups())
    # All previous tests run by default (baseline: zero ignored). No hidden skips.
    if (passed, failed, ignored, measured, filtered) != (expected, 0, 0, 0, total - expected):
        raise ValueError("Core shard result does not account for every selected test")


def run_shard(shard):
    manifest = json.loads((ARTIFACT / "manifest.json").read_text(encoding="utf-8"))
    if (
        manifest["sha"] != os.environ["GITHUB_SHA"]
        or manifest["run_id"] != os.environ["GITHUB_RUN_ID"]
    ):
        raise ValueError("Core harness artifact belongs to another run or SHA")
    relative = PurePosixPath(validate_harness_path(manifest["relative_path"]))
    name = manifest["executable"]
    if name != relative.name:
        raise ValueError("Core harness artifact name mismatch")
    source = ARTIFACT / name
    if digest(source) != manifest["sha256"]:
        raise ValueError("Core harness SHA-256 mismatch")
    target = ROOT / "target"
    exe = target.joinpath(*relative.parts)
    exe.parent.mkdir(parents=True, exist_ok=True)
    if not exe.resolve().is_relative_to(target.resolve()):
        raise ValueError("Core harness target escaped workspace")
    shutil.copyfile(source, exe)
    full = read_inventory(exe)
    if full != manifest["full"]:
        raise ValueError("Core harness inventory changed after transfer")
    assert_partition(full, manifest["shards"]["heavy"], manifest["shards"]["rest"])
    names = read_inventory(exe, SHARD_ARGS[shard])
    if names != manifest["shards"][shard] or names != expected_shard(full, shard):
        raise ValueError("Core shard test inventory mismatch")
    print(f"Core unit shard {shard}: {len(names)}/{len(full)} tests", flush=True)
    # Match Cargo's libtest cwd and dependency search location. The exact test
    # executable is built once, then invoked from the original target layout.
    env = os.environ.copy()
    env["PATH"] = str(exe.parent) + os.pathsep + env["PATH"]
    env["CARGO_MANIFEST_DIR"] = str(PACKAGE_DIR)
    lines = []
    with subprocess.Popen(
        [str(exe), "--color", "never", *SHARD_ARGS[shard]],
        cwd=PACKAGE_DIR, env=env, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace",
    ) as process:
        assert process.stdout is not None
        for line in process.stdout:
            print(line, end="", flush=True)
            lines.append(line)
        if process.wait():
            raise SystemExit(f"Core unit shard {shard} failed")
    verify_result(lines, len(names), len(full))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=["cache-key", "cache-probe", "clean", "build", "run"])
    parser.add_argument("--all-local", action="store_true")
    parser.add_argument("--profile", choices=["debug", "release"])
    parser.add_argument("--stage", choices=["restored", "cleaned", "built"])
    parser.add_argument("--shard", choices=SHARD_ARGS)
    args = parser.parse_args()
    if args.command == "cache-key":
        cache_key()
    elif args.command == "cache-probe":
        if not args.profile or not args.stage:
            parser.error("--profile and --stage required for cache-probe")
        cache_probe(args.profile, args.stage)
    elif args.command == "clean":
        if not args.profile:
            parser.error("--profile required for clean")
        clean(args.all_local, args.profile)
    elif args.command == "build":
        build()
    elif args.shard:
        run_shard(args.shard)
    else:
        parser.error("--shard required for run")


if __name__ == "__main__":
    main()
