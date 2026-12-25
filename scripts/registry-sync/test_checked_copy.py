import json
from pathlib import Path
import tempfile
import unittest

from checked_copy import copy_checked, inventory
from prepare import transform


A = "sha256:" + "a" * 64
B = "sha256:" + "b" * 64
TODO = [["org/app", "moving", A], ["org/app", "stable", B]]


class CheckedCopyTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.plans = []

    def run_copy(self, change=lambda r: r, *, exit_code=0, read_back=None):
        def run(plan, workers):
            self.assertEqual(plan.stat().st_mode & 0o777, 0o600)
            rows = json.loads(plan.read_text())
            self.plans.append((plan, rows, workers))
            records = [dict(name=n, tag=t, ok=True, digest=d, expected=d) for n, t, d in rows]
            altered = change(records)
            if altered is not None:
                report = self.root / f"copy-{plan.stem}.jsonl"
                report.write_text("".join(json.dumps(r) + "\n" for r in altered))
            return exit_code

        lookup = read_back or (lambda _, t: A if t == "moving" else B)
        return copy_checked(TODO, self.root, self.root, run, lookup,
                            workers=8, sleep=lambda _: None)

    def test_abort_on_incomplete_stale_or_extra_report(self):
        for change in (lambda r: None, lambda r: [], lambda r: r[1:], lambda r: r + r[:1],
                       lambda r: [r[0], dict(r[1], tag="other")],
                       lambda r: [r[0], dict(r[1], expected=A)],
                       lambda r: [r[0], dict(r[1], ok=1)],
                       lambda r: [r[0], dict(r[1], digest=A)]):
            with self.subTest(change=change), self.assertRaises((ValueError, FileNotFoundError)):
                self.run_copy(change)

    def test_nonzero_exit_blocks_success_even_with_complete_receipts(self):
        with self.assertRaises(RuntimeError):
            self.run_copy(exit_code=1)

    def test_fresh_read_required_for_every_tag(self):
        self.assertEqual(self.run_copy(lambda r: r[::-1]), (2, 0))
        for result in (B, None, "http 503"):
            self.assertEqual(self.run_copy(read_back=lambda *_: result), (1 if result == B else 0,
                                                                       1 if result == B else 2))

    def test_subset_retry_after_overload_gets_new_plan_and_reduced_concurrency(self):
        def transient(records):
            if len(self.plans) == 1:
                records[0].update(ok=False, err="server returned 503 Service Unavailable")
            return records

        self.assertEqual(self.run_copy(transient), (2, 0))
        first, retry = self.plans
        self.assertNotEqual(first[0], retry[0])
        self.assertEqual(first[1:], (TODO, 2))
        self.assertEqual(retry[1:], (TODO[:1], 1))

    def test_no_blind_retry_for_moving_tag_and_exhaustion_fails(self):
        for error, attempts in [("digest mismatch", 1), ("denied", 1), ("http 429", 3)]:
            self.plans.clear()
            self.assertEqual(self.run_copy(lambda r: [dict(v, ok=False, err=error) for v in r]),
                             (0, 2))
            self.assertEqual(len(self.plans), attempts)

    def test_inventory(self):
        row = f"org/app|latest|{A}|1"
        self.assertEqual(inventory([row, row, "app-build-cache|x||2"]), {("org/app", "latest"): A})
        for bad in ["org/app|latest", "a|b||1", f"org/app|latest|{B}|2"]:
            with self.assertRaises(ValueError):
                inventory([row, bad])

    def test_unknown_versions_cannot_be_installed(self):
        with self.assertRaises(ValueError):
            transform("old", "old")


if __name__ == "__main__":
    unittest.main()
