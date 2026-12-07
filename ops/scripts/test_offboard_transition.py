#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""The platform admin to developer transition (ADR 1272 section 8) against the
synthetic goat of the driver tests. No real goatnet or account is reached."""

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

from test_offboard_driver import STUB

HERE = Path(__file__).resolve().parent


class TransitionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        scripts = self.root / "ops/scripts"
        scripts.mkdir(parents=True)
        for name in ("offboard.sh", "offboard_driver.py", "offboard_subject.py",
                     "offboard_departure.py", "offboard_accounts.py", "offboard_console.py",
                     "offboard_transition.py"):
            shutil.copy(HERE / name, scripts)
        manifest = self.root / "ops/operators/test/example-user.yml"
        manifest.parent.mkdir(parents=True)
        manifest.write_text(yaml.safe_dump({"identity": {
            "handle": "example-user", "email": "person@example.test", "status": "active",
            "github": "example"}, "org": {"short_tag": "example-user"}}))
        self.bindir = self.root / "bin"
        self.bindir.mkdir()
        self.state = self.root / "state"
        self.state.mkdir()
        stub = self.bindir / "stub"
        stub.write_text(STUB)
        stub.chmod(0o755)
        for name in ("git", "goat", "op", "sleep"):
            (self.bindir / name).symlink_to(stub)
        gh = self.bindir / "gh"
        gh.write_text(STUB)
        gh.chmod(0o755)

    def invoke(self, to="developer", mode="success", apply=True):
        env = dict(os.environ, PATH=str(self.bindir) + os.pathsep + os.environ["PATH"],
                   FIXTURE_ROOT=str(self.root), FIXTURE_STATE=str(self.state), FIXTURE_MODE=mode,
                   HOME=str(self.root))
        argv = ["bash", str(self.root / "ops/scripts/offboard.sh"), "example-user",
                "--transition", to, "--goatnet", "test", "--yes"]
        if apply:
            argv += ["--apply", "--confirmed-by", "test-confirmer", "--operator", "test-operator"]
        return subprocess.run(argv, cwd=self.root, env=env, text=True, capture_output=True,
                              timeout=60, stdin=subprocess.DEVNULL)

    def calls(self):
        path = self.state / "calls.jsonl"
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def record(self):
        paths = sorted((self.root / "ops/departures").glob("*-transition.yml"))
        self.assertEqual(len(paths), 1, paths)
        return yaml.safe_load(paths[0].read_text())

    def test_developer_demotes_and_keeps_the_login(self):
        proc = self.invoke()
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        demotes = [call for call in self.calls() if "platform-admin" in call and "revoke" in call]
        self.assertEqual(len(demotes), 1)
        self.assertNotIn("--full", demotes[0])
        self.assertFalse(any("onboard" in call and "--revoke" in call for call in self.calls()))
        record = self.record()
        self.assertEqual(record["kind"], "transition")
        self.assertEqual(record["to"], {"role": "developer"})
        self.assertEqual(record["runs"][-1]["outcome"], "success")
        self.assertEqual(record["state"], "complete")
        self.assertIn("demoted", proc.stdout)
        self.assertFalse(any(call[0] == "gh" for call in self.calls()))

    def test_a_transition_record_is_never_continued_as_a_departure(self):
        self.invoke()
        import sys
        sys.path.insert(0, str(self.root / "ops/scripts"))
        import offboard_departure
        self.assertEqual(offboard_departure.records(self.root / "ops/departures", "example-user"), [])
        self.assertEqual(len(offboard_departure.records(self.root / "ops/departures",
                                                        "example-user", kind="transition")), 1)

    def test_outside_collaborator_transition_is_retired(self):
        proc = self.invoke(to="outside-collaborator")
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("unknown transition outside-collaborator", proc.stderr)
        self.assertEqual(self.calls(), [])

    def test_plan_only_changes_nothing(self):
        proc = self.invoke(apply=False)
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("PLAN ONLY", proc.stdout)
        self.assertFalse(any("revoke" in call for call in self.calls()))

    def test_designed_transitions_are_refused_by_name(self):
        for to in ("organisation",):
            proc = self.invoke(to=to)
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("designed, not built", proc.stderr)
        self.assertEqual(self.calls(), [])

    def test_admin_access_that_survives_fails_the_transition(self):
        proc = self.invoke(mode="admin-survives")
        self.assertNotEqual(proc.returncode, 0)
        self.assertEqual(self.record()["runs"][-1]["outcome"], "failed")

if __name__ == "__main__":
    unittest.main()
