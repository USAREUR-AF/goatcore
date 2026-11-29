#!/usr/bin/env python3
"""goat-zenoh restarts the router before its readiness wait, not after it.

The config tasks only notify 'Restart zenoh router' (docker compose up -d
--force-recreate). Left to the end of the play, that handler ran after
'Wait for zenoh REST endpoint' had already passed against the old router, so
the play ended with a freshly recreated router still spawning its storages
(45-60 s at a joining site) and the next phase's probe of /@/local/router
timed out. The role flushes its handlers before the wait, and nothing after
the wait notifies the restart again."""
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
ROLE = ROOT / "ops/ansible/roles/goat-zenoh"
TASKS = yaml.safe_load((ROLE / "tasks/main.yml").read_text())
HANDLERS = yaml.safe_load((ROLE / "handlers/main.yml").read_text())
RESTART = "Restart zenoh router"
WAIT = "Wait for zenoh REST endpoint"


def notifies(task):
    n = task.get("notify")
    if n is None:
        return False
    return RESTART in ([n] if isinstance(n, str) else n)


def is_flush(task):
    meta = task.get("ansible.builtin.meta", task.get("meta"))
    return meta == "flush_handlers"


class GoatZenohRestartsBeforeItWaits(unittest.TestCase):
    def setUp(self):
        self.tasks = [t for t in TASKS if isinstance(t, dict)]
        names = [t.get("name") for t in self.tasks]
        self.assertEqual(names.count(WAIT), 1)
        self.wait = names.index(WAIT)

    def test_the_restart_handler_exists(self):
        self.assertIn(RESTART, [h.get("name") for h in HANDLERS])

    def test_handlers_are_flushed_after_the_last_notify_and_before_the_wait(self):
        last_notify = max(i for i, t in enumerate(self.tasks) if notifies(t))
        flushes = [i for i, t in enumerate(self.tasks) if is_flush(t)]
        self.assertTrue(
            any(last_notify < i < self.wait for i in flushes),
            f"no flush_handlers between the last restart notify (task {last_notify}) "
            f"and the readiness wait (task {self.wait})",
        )

    def test_nothing_after_the_wait_notifies_the_restart(self):
        late = [t.get("name") for t in self.tasks[self.wait + 1:] if notifies(t)]
        self.assertEqual(late, [], "a restart notified after the wait would run unwaited at play end")


class AnsibleRunsTheFlushedRestartBeforeTheNextTask(unittest.TestCase):
    """The ordering the role relies on, shown with real ansible-playbook."""

    def test_flush_handlers_runs_the_notified_handler_in_place(self):
        play = textwrap.dedent("""\
            - hosts: localhost
              gather_facts: false
              connection: local
              handlers:
                - name: h
                  ansible.builtin.debug: {msg: HANDLER-RAN}
              tasks:
                - ansible.builtin.command: "true"
                  changed_when: true
                  notify: h
                - ansible.builtin.meta: flush_handlers
                - ansible.builtin.debug: {msg: WAIT-RAN}
            """)
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "play.yml"
            p.write_text(play)
            out = subprocess.run(
                ["ansible-playbook", "-i", "localhost,", str(p)],
                capture_output=True, text=True, check=True,
            ).stdout
        self.assertLess(out.index("HANDLER-RAN"), out.index("WAIT-RAN"), out)


if __name__ == "__main__":
    unittest.main()
