"""The pull-request mutation check compares the diff's score with
mutants.diff_floor in ops/quality/rust/baseline.json. A baseline without that
floor must fail the check, not let every diff pass, and the committed baseline
carries the floor `mutants.py record` would write: the lowest recorded scope score."""
import argparse
import contextlib
import importlib.util
import io
import json
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]


def load_mutants():
    spec = importlib.util.spec_from_file_location("quality_mutants", ROOT / "ops/quality/rust/mutants.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


class DiffFloor(unittest.TestCase):
    def check(self, diff_floor, score):
        m = load_mutants()
        m.load = lambda: {"mutants": {"diff_floor": diff_floor, "scopes": {}}}
        m.tally = lambda outs: {"total": 4, "caught": 3, "missed": 1, "timeout": 0, "unviable": 0,
                                "score": score, "missed_mutants": []}
        with contextlib.redirect_stdout(io.StringIO()) as out:
            rc = m.cmd_check(argparse.Namespace(diff=True, scope=None, out=["unused"]))
        return rc, out.getvalue()

    def test_a_baseline_without_a_diff_floor_fails_the_diff_check(self):
        rc, out = self.check(None, 0.75)
        self.assertEqual(rc, 1, out)
        self.assertIn("no mutants.diff_floor", out)

    def test_a_diff_score_under_the_floor_fails_and_one_at_or_over_it_passes(self):
        self.assertEqual(self.check(0.8, 0.75)[0], 1)
        self.assertEqual(self.check(0.75, 0.75)[0], 0)
        self.assertEqual(self.check(0.5, 0.75)[0], 0)

    def test_the_committed_diff_floor_is_the_lowest_recorded_scope_score(self):
        m = json.loads((ROOT / "ops/quality/rust/baseline.json").read_text())["mutants"]
        scores = [s["score"] for s in m["scopes"].values() if s.get("score") is not None]
        self.assertTrue(scores)
        self.assertEqual(m["diff_floor"], min(scores))


if __name__ == "__main__":
    unittest.main()
