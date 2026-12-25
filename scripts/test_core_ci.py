"""CI regression checks for cache ownership and complete libtest partition."""
import unittest
import core_ci as ci


class CoreCiTests(unittest.TestCase):
    def test_dependency_closure_excludes_unrelated_remote_registry_packages(self):
        lock = {"package": [
            {"name": "evohime-core", "dependencies": ["libA", "other 1.0.0"]},
            {"name": "libA", "dependencies": ["libB"]},
            {"name": "libB"},
            {"name": "unused"},
            {"name": "other", "source": "registry+example"},
        ]}
        self.assertEqual(ci.local_dependencies(lock), {"evohime-core", "libA", "libB"})

    def test_cache_paths_cover_contracts_without_publication_scripts(self):
        paths = ci.cache_input_paths({"evohime-core": "crates/core", "libA": "crates/a"})
        self.assertIn("contracts", paths)
        self.assertIn("crates/a", paths)
        self.assertIn("scripts/core_ci.py", paths)
        self.assertNotIn("crates/core", paths)
        self.assertNotIn("scripts", paths)
        self.assertNotIn("scripts/publish-compatible-manifest.ps1", paths)

    def test_normalize_only_exact_ci_inputs(self):
        import os
        import subprocess
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from unittest.mock import patch
        with TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root,
                                               stderr=subprocess.STDOUT)
            git("init")
            git("config", "user.email", "ci@example.invalid")
            git("config", "user.name", "CI fixture")
            git("config", "core.autocrlf", "false")
            source = root / "dependency.rs"
            core = root / "core.rs"
            source.write_bytes(b"dependency\n")
            core.write_bytes(b"core\n")
            git("add", source.name, core.name)
            git("commit", "-m", "fixture")
            head = git("rev-parse", "HEAD").decode().strip()
            paths = [source.name]
            initial = ci.source_snapshot(root, paths)[0]
            original_core_time = core.stat().st_mtime_ns
            with patch.dict(os.environ, {"GITHUB_ACTIONS": "false"}):
                with self.assertRaisesRegex(ValueError, "Windows CI checkout"):
                    ci.normalize_ci_sources(root, paths)
            env = {"GITHUB_ACTIONS": "true", "RUNNER_OS": "Windows",
                   "GITHUB_WORKSPACE": str(root), "GITHUB_SHA": head}
            with patch.dict(os.environ, env):
                self.assertEqual(ci.normalize_ci_sources(root, paths), initial)
                self.assertEqual(source.stat().st_mtime_ns, ci.SOURCE_MTIME_NS)
                self.assertEqual(core.stat().st_mtime_ns, original_core_time)
                os.utime(source, ns=(1234567890000000000, 1234567890000000000))
                self.assertEqual(ci.normalize_ci_sources(root, paths), initial)
                source.write_bytes(b"modified\n")
                self.assertNotEqual(ci.source_snapshot(root, paths)[0], initial)
                with self.assertRaisesRegex(ValueError, "tracked or untracked changes"):
                    ci.normalize_ci_sources(root, paths)
                git("checkout", "--", source.name)
                (root / "untracked.rs").write_bytes(b"untracked")
                with self.assertRaisesRegex(ValueError, "tracked or untracked changes"):
                    ci.normalize_ci_sources(root, [source.name, "untracked.rs"])
                with patch.dict(os.environ, {"GITHUB_SHA": "wrong"}):
                    with self.assertRaisesRegex(ValueError, "HEAD does not match"):
                        ci.normalize_ci_sources(root, paths)

    def test_cache_inventory_is_read_only_and_counts_only_local_artifacts(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as temp:
            root = Path(temp)
            profile = root / "target" / "debug"
            mark = profile / ".fingerprint" / "lib-a-123"
            mark.mkdir(parents=True)
            deps = profile / "deps"
            deps.mkdir()
            lib = deps / "liblib_a-123.rlib"
            lib.write_bytes(b"fixture")
            before = lib.stat().st_mtime_ns
            self.assertEqual(ci.cache_inventory(root, "debug", ["lib-a", "lib-b"]), {
                "lib-a": {"fingerprints": 1, "libraries": 1},
                "lib-b": {"fingerprints": 0, "libraries": 0},
            })
            self.assertEqual(lib.stat().st_mtime_ns, before)
            self.assertEqual(lib.read_bytes(), b"fixture")
            with self.assertRaises(ValueError):
                ci.cache_inventory(root, "../escape", ["lib-a"])

    def test_cache_inventory_supports_cargo_unit_based_layout(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as temp:
            root = Path(temp)
            unit = root / "target" / "release" / "build" / "lib-a" / "ab123"
            (unit / "fingerprint").mkdir(parents=True)
            out = unit / "out"
            out.mkdir()
            lib = out / "liblib_a-ab123.rlib"
            lib.write_bytes(b"fixture")
            self.assertEqual(ci.cache_inventory(root, "release", ["lib-a"]), {
                "lib-a": {"fingerprints": 1, "libraries": 1},
            })
            self.assertEqual(lib.read_bytes(), b"fixture")

    def test_clean_command_selects_the_requested_profile(self):
        names = ["evohime-core", "lib-a"]
        self.assertEqual(ci.clean_command(names, "release"),
                         ["cargo", "clean", "--locked", "--release",
                          "-p", "evohime-core", "-p", "lib-a"])
        self.assertEqual(ci.clean_command(names, "debug"),
                         ["cargo", "clean", "--locked", "--profile", "dev",
                          "-p", "evohime-core", "-p", "lib-a"])
        for bad in ("", "test", "../escape"):
            with self.assertRaises(ValueError):
                ci.clean_command(names, bad)
        with self.assertRaises(ValueError):
            ci.clean_command([], "release")

    def test_clean_verification_rejects_stale_profile_outputs(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as temp:
            root = Path(temp)
            release = root / "target" / "release"
            release.mkdir(parents=True)
            binary = release / "evohime-core.exe"
            binary.write_bytes(b"old core")
            # Cleaning debug must not be confused with cleaning release.
            ci.assert_cleaned(root, "debug", ["evohime-core"])
            with self.assertRaisesRegex(ValueError, "stale release"):
                ci.assert_cleaned(root, "release", ["evohime-core"])
            self.assertEqual(binary.read_bytes(), b"old core")
            binary.unlink()
            unit = release / "build" / "evohime-core" / "ab123" / "out"
            unit.mkdir(parents=True)
            exe = unit / "evohime_core-a1.exe"
            exe.write_bytes(b"old test")
            with self.assertRaisesRegex(ValueError, "evohime-core"):
                ci.assert_cleaned(root, "release", ["evohime-core"])
            exe.unlink()
            deps = release / "deps"
            deps.mkdir()
            lib = deps / "liblib_a-123.rlib"
            lib.write_bytes(b"old dependency")
            ci.assert_cleaned(root, "release", ["evohime-core"])
            with self.assertRaisesRegex(ValueError, "lib-a"):
                ci.assert_cleaned(root, "release", ["evohime-core", "lib-a"])
            lib.unlink()
            ci.assert_cleaned(root, "release", ["evohime-core", "lib-a"])

    def test_partition_covers_every_test_and_fails_closed(self):
        full = ci.inventory([
            "ipc_bridge::tests::first: test",
            "tool_simulation_runtime::tests::second: test",
            "future_module::test_addition: test",
            "new::test: test", "4 tests, 0 benchmarks",
        ])
        heavy = ci.expected_shard(full, "heavy")
        rest = ci.expected_shard(full, "rest")
        ci.assert_partition(full, heavy, rest)
        self.assertEqual(len(heavy), 2)
        self.assertEqual(len(rest), 2)
        for bad in (rest[:-1], rest + heavy[:1], []):
            with self.assertRaises(ValueError):
                ci.assert_partition(full, heavy, bad)
        with self.assertRaises(ValueError):
            ci.inventory(["duplicate: test", "duplicate: test"])
        with self.assertRaises(ValueError):
            ci.inventory(["bench: benchmark"])

    def test_execution_summary_requires_all_selected_tests(self):
        ci.verify_result(["test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out;"], 2, 4)
        for wrong in (
            "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 2 filtered out;",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out;",
            "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out;",
        ):
            with self.assertRaises(ValueError):
                ci.verify_result([wrong], 2, 4)

    def test_cargo_layout_is_not_hard_coded_and_paths_are_bounded(self):
        from pathlib import Path
        root = Path("target")
        for relative in (
            "debug/deps/evohime_core-a1.exe",
            "debug/build/evohime-core-123/evohime_core.exe",
            "x86_64-pc-windows-msvc/debug/deps/evohime_core-f1.exe",
        ):
            self.assertEqual(ci.relative_harness_path(root / relative, [root]), relative)
        for bad in (
            "../evohime_core.exe", "/evohime_core.exe", "C:/evohime_core.exe",
            "debug/../evohime_core.exe", "debug\\evohime_core.exe", "debug/other.exe",
        ):
            with self.assertRaises(ValueError):
                ci.validate_harness_path(bad)
        with self.assertRaises(ValueError):
            ci.relative_harness_path(Path("other/evohime_core.exe"), [root])

    def test_uniquely_select_only_library_test_harness(self):
        record = {"reason": "compiler-artifact", "target": {"name": "evohime_core", "kind": ["lib"]},
                  "profile": {"test": True}, "executable": "evohime_core-ab123.exe"}
        other = {"reason": "compiler-artifact", "target": {"name": "unrelated", "kind": ["lib"]},
                 "profile": {"test": True}, "executable": "unrelated.exe"}
        self.assertEqual(ci.find_executable([other, record]), record["executable"])
        for bad in ([other], [record, record]):
            with self.assertRaises(ValueError):
                ci.find_executable(bad)


if __name__ == "__main__":
    unittest.main()
