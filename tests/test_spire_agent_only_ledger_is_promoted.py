"""An agent-only SPIRE node's rollback-ledger row is promoted, not left pending.

The spire role depends on rollback-ledger (roles/spire/meta/main.yml), which appends
the deploy's row as `pending` before the role runs and promotes it in the
`rollback-ledger promote` handler at the end of the play. On an agent-only node
(a network-jump machine) tasks/main.yml runs tasks/agent-only.yml and then ends
the host with `meta: end_host`, and Ansible runs no handler a host notified
before end_host. Without a flush, the row stays `pending`, and goatbuilder diff
reads the node's spire ledger as pending (acceptance row
deploy-ledgers-match-main). The agent-only path therefore flushes the handlers
as its last task; the co-located path keeps its row in the queue until the
play's end, as before.

Checked:
  - Ansible: a handler notified before `meta: end_host` does not run, and does
    run when the handlers are flushed first (ansible-playbook, local);
  - tasks/main.yml ends an agent-only host right after including
    tasks/agent-only.yml, and the last task of tasks/agent-only.yml flushes the
    handlers.

Run: python3 -m pytest tests/test_spire_agent_only_ledger_is_promoted.py
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
TASKS = ROOT / "ops/ansible/roles/spire/tasks"


def require_ansible_playbook(case):
    if shutil.which("ansible-playbook"):
        return
    if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
        case.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
    case.skipTest("ansible-playbook is required")


class EndHostSkipsHandlers(unittest.TestCase):
    def run_play(self, flush):
        require_ansible_playbook(self)
        tasks = [{"name": "notify", "ansible.builtin.command": "true", "changed_when": True, "notify": "promote"}]
        if flush:
            tasks.append({"name": "flush", "ansible.builtin.meta": "flush_handlers"})
        tasks.append({"name": "end", "ansible.builtin.meta": "end_host"})
        play = [{"hosts": "localhost", "gather_facts": False, "tasks": tasks,
                 "handlers": [{"name": "promote", "ansible.builtin.debug": {"msg": "PROMOTED"}}]}]
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            (d / "p.yml").write_text(yaml.safe_dump(play))
            (d / "a.cfg").write_text("[defaults]\n")
            env = {k: v for k, v in os.environ.items() if not k.startswith("ANSIBLE_")}
            env.update({"ANSIBLE_CONFIG": str(d / "a.cfg"), "ANSIBLE_LOCAL_TEMP": str(d / "tmp"),
                        "ANSIBLE_HOME": str(d / "home"), "ANSIBLE_NOCOLOR": "1"})
            r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-c", "local", str(d / "p.yml")],
                               capture_output=True, text=True, env=env, timeout=120, cwd=d)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return "PROMOTED" in r.stdout

    def test_a_handler_notified_before_end_host_runs_only_when_flushed(self):
        self.assertFalse(self.run_play(flush=False))
        self.assertTrue(self.run_play(flush=True))


class AgentOnlyPathFlushes(unittest.TestCase):
    def test_main_ends_an_agent_only_host_right_after_the_agent_only_path(self):
        main = yaml.safe_load((TASKS / "main.yml").read_text())
        i = next(n for n, t in enumerate(main) if t.get("ansible.builtin.include_tasks") == "agent-only.yml")
        self.assertEqual(main[i + 1].get("ansible.builtin.meta"), "end_host", main[i + 1])

    def test_the_agent_only_path_ends_by_flushing_the_handlers(self):
        tasks = yaml.safe_load((TASKS / "agent-only.yml").read_text())
        self.assertEqual(tasks[-1].get("ansible.builtin.meta"), "flush_handlers", tasks[-1])


if __name__ == "__main__":
    unittest.main()
