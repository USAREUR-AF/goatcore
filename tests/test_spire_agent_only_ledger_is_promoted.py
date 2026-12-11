"""An agent-only SPIRE node's rollback-ledger row is promoted, not left pending.

The spire role depends on rollback-ledger (roles/spire/meta/main.yml), which appends
the deploy's row as `pending` before the role runs. On the handler path the
`rollback-ledger promote` handler promotes it at the end of the play. On an
agent-only node (a network-jump machine) tasks/main.yml runs tasks/agent-only.yml
and then ends the host with `meta: end_host`, and Ansible runs no handler a host
notified before end_host, so the row stayed `pending` and goatbuilder diff read
the node's spire ledger as pending (acceptance row deploy-ledgers-match-main).

The spire role therefore promotes explicitly (rollback_promote_mode: explicit,
docs/design/universal-deploy-rollback.md): each deploy path ends with
`include_role: rollback-ledger, tasks_from: promote` for each row it wrote,
after its last check, so a path that fails earlier leaves the row `pending`.
The rows: spire (ref spire_server_image) where a server runs, and spire-agent
(ref spire_agent_image) on every path. An agent-only node writes the agent's
row alone, so a group that carries only the spire-agent component, and so
renders no server pin, deploys it.

Checked:
  - Ansible: a handler notified before `meta: end_host` does not run (local
    ansible-playbook), which is why the handler path cannot serve this node;
  - tasks/main.yml ends an agent-only host right after including
    tasks/agent-only.yml;
  - the meta stanzas declare explicit mode with those components and refs,
    the server's skipped on an agent-only node;
  - the last task of tasks/agent-only.yml is the agent's promote, and the two
    tasks of tasks/main.yml before its summary are the server's and the agent's;
  - the image check asks an agent-only node for spire_agent_image alone.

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


SERVER = ("spire", "{{ spire_server_image }}")
AGENT = ("spire-agent", "{{ spire_agent_image }}")


def is_promote(task, row):
    inc = task.get("ansible.builtin.include_role") or {}
    v = task.get("vars") or {}
    return (inc.get("name") == "rollback-ledger" and inc.get("tasks_from") == "promote"
            and (v.get("rollback_component"), v.get("rollback_ref")) == row)


class SpirePromotesExplicitly(unittest.TestCase):
    def test_main_ends_an_agent_only_host_right_after_the_agent_only_path(self):
        main = yaml.safe_load((TASKS / "main.yml").read_text())
        i = next(n for n, t in enumerate(main) if t.get("ansible.builtin.include_tasks") == "agent-only.yml")
        self.assertEqual(main[i + 1].get("ansible.builtin.meta"), "end_host", main[i + 1])

    def test_the_ledger_dependencies_declare_explicit_promotion(self):
        meta = yaml.safe_load((ROOT / "ops/ansible/roles/spire/meta/main.yml").read_text())
        deps = [d for d in meta["dependencies"] if isinstance(d, dict) and d.get("role") == "rollback-ledger"]
        rows = {(d["vars"].get("rollback_component"), d["vars"].get("rollback_ref")): d for d in deps}
        self.assertEqual(set(rows), {SERVER, AGENT}, deps)
        for d in deps:
            self.assertEqual(d["vars"].get("rollback_promote_mode"), "explicit", d)
        self.assertEqual(rows[SERVER].get("when"), "not (spire_agent_only | default(false) | bool)", rows[SERVER])
        self.assertNotIn("when", rows[AGENT])

    def test_an_agent_only_node_needs_only_the_agent_image(self):
        main = yaml.safe_load((TASKS / "main.yml").read_text())
        check = next(t for t in main if t.get("name") == "spire | fail loud if images unpinned")
        when = " ".join(check["when"].split())
        self.assertIn("(not (spire_agent_only | default(false) | bool) and (spire_server_image", when)
        self.assertTrue(when.endswith("or (spire_agent_image | default('TODO_PIN_unset')) is search('TODO_PIN')"), when)

    def test_the_agent_only_path_ends_by_promoting_its_row(self):
        tasks = yaml.safe_load((TASKS / "agent-only.yml").read_text())
        self.assertTrue(is_promote(tasks[-1], AGENT), tasks[-1])
        self.assertFalse(any(is_promote(t, SERVER) for t in tasks))

    def test_the_co_located_path_promotes_its_row_after_its_last_step(self):
        main = yaml.safe_load((TASKS / "main.yml").read_text())
        self.assertTrue(main[-1].get("name", "").endswith("| summary"), main[-1])
        self.assertTrue(is_promote(main[-3], SERVER), main[-3])
        self.assertTrue(is_promote(main[-2], AGENT), main[-2])
        self.assertEqual(sum(is_promote(t, r) for t in main for r in (SERVER, AGENT)), 2)


if __name__ == "__main__":
    unittest.main()
