"""Offline retention policy tests (run by CI)."""
import datetime as dt
import unittest
from ci_actions_history_cleanup import eligible, protected_runs, MAX_DELETE, UTC


def run(run_id, workflow=1, conclusion="failure", status="completed",
        created="2026-01-01T00:00:00Z", updated=None):
    return dict(id=run_id, workflow_id=workflow, conclusion=conclusion,
                status=status, created_at=created, updated_at=updated or created)


class RetentionTests(unittest.TestCase):
    def test_batch_limit(self):
        self.assertEqual(MAX_DELETE, 600)

    def test_latest_five_and_last_success_per_workflow(self):
        runs = [run(i) for i in range(2, 9)] + [
            run(1, conclusion="success"), run(10, workflow=2)]
        self.assertEqual(protected_runs(runs, {2}, {3}),
                         {1, 2, 3, 4, 5, 6, 7, 8, 10})

    def test_eligibility(self):
        cutoff = dt.datetime(2026, 1, 8, tzinfo=UTC)
        self.assertTrue(eligible(run(1), cutoff, set()))
        self.assertFalse(eligible(run(1), cutoff, {1}))
        self.assertFalse(eligible(run(1, status="in_progress"), cutoff, set()))
        self.assertFalse(eligible(run(1, created="2026-01-08T00:00:00Z"), cutoff, set()))
        self.assertFalse(eligible(run(1, updated="2026-01-09T00:00:00Z"), cutoff, set()))


if __name__ == "__main__":
    unittest.main()
