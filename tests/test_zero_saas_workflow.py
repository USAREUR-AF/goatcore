#!/usr/bin/env python3
"""The zero-SaaS standup runs in CI on every change to what the goatlite image is
made from, and keeps its record (.github/workflows/goatlite-vm-image.yml).

"No outside account" is a stated property of a goatlite: it is measured or not
claimed (docs/design/goatbuilder-v1-gate.md, "Zero-SaaS standup, measured"). The
lab run (ops/vm-image/zero-saas/) is that measurement; this keeps it from being a
job that only runs when someone remembers to start it.

Run: python3 -m pytest tests/test_zero_saas_workflow.py -v
"""
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
WF_PATH = ROOT / ".github/workflows/goatlite-vm-image.yml"
WF = yaml.safe_load(WF_PATH.read_text())
# PyYAML reads the bare key `on` as True.
ON = WF.get("on", WF.get(True))
JOB = WF["jobs"]["zero-saas-standup"]


class Triggers(unittest.TestCase):
    def test_runs_on_push_to_main_and_on_pull_requests(self):
        self.assertIn("push", ON)
        self.assertIn("pull_request", ON)
        self.assertNotIn("if", JOB, "no condition keeps the job to a run started by hand")

    def test_a_change_to_the_lab_or_the_render_starts_it(self):
        for event in ("push", "pull_request"):
            paths = ON[event]["paths"]
            for p in ("ops/vm-image/**", "ops/scripts/goatlite-render.py", ".github/workflows/goatlite-vm-image.yml"):
                self.assertIn(p, paths, f"{event} paths carry {p}")

    def test_it_stands_up_from_the_image_just_built(self):
        self.assertEqual(JOB["needs"], "build")


class Record(unittest.TestCase):
    def upload(self):
        steps = [s for s in JOB["steps"] if str(s.get("uses", "")).startswith("actions/upload-artifact@")]
        self.assertEqual(len(steps), 1)
        return steps[0]

    def test_the_record_is_uploaded_whatever_the_result(self):
        self.assertEqual(self.upload().get("if"), "always()")

    def test_the_record_is_kept_ninety_days(self):
        self.assertEqual(self.upload()["with"]["retention-days"], 90)

    def test_a_missing_record_fails_the_job(self):
        self.assertEqual(self.upload()["with"]["if-no-files-found"], "error")


class Discipline(unittest.TestCase):
    """docs/design/ci-discipline.md W1-W3, for this job."""

    def test_external_actions_are_pinned_by_full_sha(self):
        for s in JOB["steps"]:
            uses = s.get("uses")
            if uses and not uses.startswith("./"):
                ref = uses.split("@", 1)[1]
                self.assertRegex(ref, r"^[0-9a-f]{40}$", uses)

    def test_read_only_and_packages_read_for_apt_failover(self):
        self.assertEqual(WF["permissions"], {"contents": "read"})
        self.assertEqual(JOB["permissions"], {"contents": "read", "packages": "read"})


if __name__ == "__main__":
    unittest.main()
