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
