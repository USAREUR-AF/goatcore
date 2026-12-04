#!/usr/bin/env python3
"""ops/e2e/partition-drill.py preflight (gate row I5, the design's gate G4).

The drill admits a person and enrols a machine at each of two sites while they
are cut apart, so it can pass only on a goatnet where every write class is open
at every site (docs/design/island-mode-multi-writer.md §9.4). Preflight answers
that in seconds, from the goatnet's own group_vars and the gate G3 record, before
any host is touched, and the drill's record names the step that stopped it."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DRILL = ROOT / "ops/e2e/partition-drill.py"
EVERY_CLASS = ["1", "2", "3", "4", "5"]


def run(vars_text, record=None, extra=()):
    with tempfile.TemporaryDirectory() as d:
        d = Path(d)
        (d / "vars.yml").write_text(vars_text)
        args = [sys.executable, str(DRILL), "preflight", "--vars", str(d / "vars.yml"), "--record", str(d / "rec")]
        if record is not None:
            (d / "g3.json").write_text(json.dumps(record))
            args += ["--g3", str(d / "g3.json")]
        p = subprocess.run(args + list(extra), capture_output=True, text=True, cwd=ROOT)
        rec = json.loads((d / "rec/drill.json").read_text()) if (d / "rec/drill.json").is_file() else None
        return p, rec


def passed(*classes):
    return {"passed": {c: c in classes for c in EVERY_CLASS}}


class Preflight(unittest.TestCase):
    def test_a_goatnet_with_no_class_open_stops_at_preflight_naming_each_class(self):
        p, rec = run("island_write_classes: []\n", passed(*EVERY_CLASS))
        self.assertEqual(p.returncode, 3, p.stderr)
        self.assertIn("class 1, 2, 3, 4, 5", p.stderr)
        self.assertIn("island-mode-multi-writer.md", p.stderr)
        self.assertEqual(rec["stopped_at"], "preflight")

    def test_a_listed_class_that_has_not_passed_g3_stops_with_gb_475(self):
        p, rec = run("island_write_classes: [1, 2, 3, 4, 5]\n", passed("1", "2", "4", "5"))
        self.assertEqual(p.returncode, 3, p.stderr)
        self.assertIn("GB-475", p.stderr)
        self.assertIn("class 3", p.stderr)
        self.assertNotIn("class 1", p.stderr.split("GB-475", 1)[1])
        self.assertEqual(rec["stopped_at"], "preflight")

    def test_every_class_open_and_passed_clears_preflight(self):
        p, rec = run("island_write_classes: ['1', 2, 3, 4, 5]\n", passed(*EVERY_CLASS))
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIsNone(rec["stopped_at"])
        self.assertEqual(rec["steps"][0], {"step": "preflight", "result": "ok"})

    def test_the_record_lists_every_drill_step_and_which_ran(self):
        _, rec = run("island_write_classes: []\n", passed())
        self.assertEqual([s["step"] for s in rec["steps"]],
                         ["preflight", "cut", "admit-a", "admit-b", "enrol-a", "enrol-b", "heal", "agree"])
        self.assertEqual({s["result"] for s in rec["steps"][1:]}, {"not run"})
        self.assertRegex(rec["goatcore"], r"^[0-9a-f]{40}$")

    def test_no_g3_record_passes_no_class(self):
        with tempfile.TemporaryDirectory() as d:
            p, rec = run("island_write_classes: [1, 2, 3, 4, 5]\n", None, ["--g3", str(Path(d) / "absent.json")])
        self.assertEqual(p.returncode, 3, p.stderr)
        self.assertIn("no gate G3 record", p.stderr)

    def test_the_committed_record_and_defaults_stop_the_drill_today(self):
        # What the drill says about a goatnet at main's defaults: the
        # all.yml value, read against the committed G3 record.
        p, rec = run((ROOT / "ops/ansible/group_vars/all.yml").read_text(), extra=())
        self.assertEqual(p.returncode, 3, p.stderr)
        self.assertEqual(rec["stopped_at"], "preflight")


if __name__ == "__main__":
    unittest.main()
