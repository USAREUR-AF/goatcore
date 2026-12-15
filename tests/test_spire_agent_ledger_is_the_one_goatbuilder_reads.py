"""goatbuilder's convergence read for spire-agent is the ledger file the spire role writes.

`goatbuilder deploy --component spire-agent` verifies a run by reading the newest row of
/var/lib/goat/<ledger>/deploy-history.jsonl on each host (crates/goatbuilder/src/inputs/deploy.rs,
`ledger_read`), and status and diff read the same file. <ledger> is the component's
`ledger_component` in ops/pins/fleet-pins.yaml, or the component's own name when it declares
none (crates/goatbuilder/src/config.rs). rollback-ledger writes its row to
/var/lib/goat/<rollback_component>/deploy-history.jsonl (roles/rollback-ledger/defaults/main.yml).
In lab run enc-spire-agent-6 the spire role recorded only the `spire` ledger on a network-jump
machine and goatbuilder read `spire-agent`'s file there: NO_LEDGER, not converged.

Checked:
  - goatbuilder reads /var/lib/goat/<ledger>/deploy-history.jsonl, and rollback-ledger writes
    /var/lib/goat/<rollback_component>/deploy-history.jsonl;
  - spire-agent's ledger in fleet-pins.yaml is the rollback_component of one of the spire role's
    rollback-ledger dependencies, whose ref is spire-agent's pinned variable, promoted explicitly;
  - both deploy paths of the role, the co-located server's (tasks/main.yml) and an agent-only
    node's (tasks/agent-only.yml), promote that ledger with that ref;
  - no other pinned component names that ledger.

Run: python3 -m pytest tests/test_spire_agent_ledger_is_the_one_goatbuilder_reads.py
"""
from pathlib import Path
import re
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
PINS = ROOT / "ops/pins/fleet-pins.yaml"
ROLE = ROOT / "ops/ansible/roles/spire"
LEDGER_DEFAULTS = ROOT / "ops/ansible/roles/rollback-ledger/defaults/main.yml"
GB_DEPLOY_INPUTS = ROOT / "crates/goatbuilder/src/inputs/deploy.rs"


def components():
    return yaml.safe_load(PINS.read_text())["components"]


def ledger_of(name, spec):
    """The ledger goatbuilder reads for a component (config.rs: ledger_component, else the name)."""
    v = spec.get("ledger_component")
    return v if isinstance(v, str) and v else name


def promotes(tasks, component, ref):
    return [t for t in tasks
            if (t.get("ansible.builtin.include_role") or {}).get("name") == "rollback-ledger"
            and (t.get("ansible.builtin.include_role") or {}).get("tasks_from") == "promote"
            and (t.get("vars") or {}).get("rollback_component") == component
            and (t.get("vars") or {}).get("rollback_ref") == ref]


class SpireAgentLedgerIsTheOneGoatbuilderReads(unittest.TestCase):
    def setUp(self):
        self.spec = components()["spire-agent"]
        self.ledger = ledger_of("spire-agent", self.spec)
        self.ref = "{{ %s }}" % self.spec["var"]

    def test_goatbuilder_reads_the_path_rollback_ledger_writes(self):
        src = GB_DEPLOY_INPUTS.read_text()
        self.assertIn('"tail -n 1 /var/lib/goat/{}/deploy-history.jsonl 2>/dev/null || echo NO_LEDGER"', src)
        self.assertIn(".unwrap_or(name)", (ROOT / "crates/goatbuilder/src/config.rs").read_text())
        d = yaml.safe_load(LEDGER_DEFAULTS.read_text())
        self.assertEqual(d["rollback_ledger_dir"], "/var/lib/goat/{{ rollback_component }}")
        self.assertEqual(d["rollback_ledger_path"], "{{ rollback_ledger_dir }}/deploy-history.jsonl")

    def test_the_pin_names_the_agents_own_ledger(self):
        self.assertEqual(self.spec.get("ledger_component"), "spire-agent")
        others = [n for n, s in components().items()
                  if n != "spire-agent" and isinstance(s, dict) and ledger_of(n, s) == self.ledger]
        self.assertEqual(others, [], "another component reads the same ledger")

    def test_the_spire_role_records_that_ledger_with_the_agents_image(self):
        meta = yaml.safe_load((ROLE / "meta/main.yml").read_text())
        deps = [d["vars"] for d in meta["dependencies"]
                if isinstance(d, dict) and d.get("role") == "rollback-ledger"
                and d.get("vars", {}).get("rollback_component") == self.ledger]
        self.assertEqual(len(deps), 1, meta["dependencies"])
        self.assertEqual(deps[0].get("rollback_ref"), self.ref)
        self.assertEqual(deps[0].get("rollback_promote_mode"), "explicit")
        led_meta = yaml.safe_load((ROOT / "ops/ansible/roles/rollback-ledger/meta/main.yml").read_text())
        self.assertTrue(led_meta.get("allow_duplicates"), "a second dependency would be de-duplicated")

    def test_both_deploy_paths_promote_it(self):
        for path in ("tasks/main.yml", "tasks/agent-only.yml"):
            with self.subTest(path=path):
                tasks = yaml.safe_load((ROLE / path).read_text())
                self.assertEqual(len(promotes(tasks, self.ledger, self.ref)), 1, path)


    def test_each_path_checks_the_running_agent_right_before_promoting_it(self):
        # The SVID checks read the stored agent-data.json, which an earlier agent's
        # unexpired SVID still fills after an upgrade: only a check of the running
        # process keeps a new image that fails after `up -d` from being recorded.
        for path in ("tasks/main.yml", "tasks/agent-only.yml"):
            with self.subTest(path=path):
                tasks = yaml.safe_load((ROLE / path).read_text())
                i = tasks.index(promotes(tasks, self.ledger, self.ref)[0])
                checks = [n for n, t in enumerate(tasks) if t.get("ansible.builtin.import_tasks") == "agent-health.yml"]
                self.assertEqual(len(checks), 1, path)
                self.assertLess(checks[0], i)
                between = [t for t in tasks[checks[0] + 1:i] if not promotes([t], "spire", "{{ spire_server_image }}")]
                self.assertEqual(between, [], "only the spire row's promotion may sit between them")
        check = yaml.safe_load((ROLE / "tasks/agent-health.yml").read_text())[0]
        argv = check["ansible.builtin.command"]["argv"]
        self.assertEqual(argv[:3], ["docker", "exec", "spire-agent"])
        self.assertEqual(argv[3:5], ["{{ spire_bin_dir }}/spire-agent", "healthcheck"])
        conf = (ROLE / "templates/agent.conf.j2").read_text()
        self.assertIn('socket_path = "%s"' % argv[argv.index("-socketPath") + 1], conf, "the socket the agent serves")
        self.assertEqual(check["until"], "spire_agent_health.rc == 0")
        self.assertIn("retries", check)

if __name__ == "__main__":
    unittest.main()
