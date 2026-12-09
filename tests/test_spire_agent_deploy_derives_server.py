"""spire-agent-deploy.yml finds the agent's own site's SPIRE server when the caller names none.

goatbuilder deploy --component spire-agent runs the play with -e target=<group> alone;
join-node passes spire_agent_ca_holder and spire_agent_server_address itself. Each case
runs the play's own pre_tasks (all but the last, which makes a directory) on an inventory
of synthetic hosts on localhost and reads the values the role would get.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
PLAY = ROOT / "ops/ansible/spire-agent-deploy.yml"

LOCAL = {"ansible_connection": "local", "ansible_python_interpreter": "auto_silent"}
SERVER = {"site_id": "zagros", "spire_enabled": True, "spire_server_bind_address": "192.0.2.10",
          "spire_server_host_port": "8083"}


def inventory(**hosts):
    return {"all": {"hosts": {name: {**LOCAL, **v} for name, v in hosts.items()},
                    "children": {"zagros_network_jump_hosts": {"hosts": {"nj-1": None}}}}}


class SpireAgentDeployDerivesTheServer(unittest.TestCase):
    def setUp(self):
        if not shutil.which("ansible-playbook"):
            if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
                self.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
            self.skipTest("ansible-playbook is required")

    def run_play(self, inv, extra=None):
        """(returncode, {holder, address, port}, output) for host nj-1."""
        play = yaml.safe_load(PLAY.read_text())[0]
        pre = play["pre_tasks"]
        self.assertEqual(pre[-1]["name"], "The compose directory the agent's overlay is written to")
        with tempfile.TemporaryDirectory() as d:
            out = Path(d) / "values.json"
            book = [{
                "hosts": "zagros_network_jump_hosts", "gather_facts": False,
                "vars": {**play.get("vars", {}), "spire_agent_ca_holder": "", "spire_agent_site_id": "",
                         "spire_agent_server_address": "", "spire_agent_server_port": 8081},
                "tasks": pre[:-1] + [{"ansible.builtin.copy": {"dest": str(out), "content": (
                    '{"holder": "{{ spire_agent_ca_holder }}", "address": "{{ spire_agent_server_address }}",'
                    ' "port": "{{ spire_agent_server_port }}"}')}}],
            }]
            (Path(d) / "play.yml").write_text(yaml.safe_dump(book))
            (Path(d) / "inv.yml").write_text(yaml.safe_dump(inv))
            argv = ["ansible-playbook", "-i", str(Path(d) / "inv.yml"), str(Path(d) / "play.yml")]
            for e in extra or []:
                argv += ["-e", e]
            r = subprocess.run(argv, capture_output=True, text=True)
            got = json.loads(out.read_text()) if out.exists() else {}
            return r.returncode, got, r.stdout + r.stderr

    def test_the_sites_one_server_its_address_and_host_port(self):
        rc, got, log = self.run_play(inventory(**{"nj-1": {"site_id": "zagros"}, "core-a": SERVER,
                                                  "core-b": {**SERVER, "site_id": "beta", "spire_server_bind_address": "192.0.2.20"}}))
        self.assertEqual(rc, 0, log)
        self.assertEqual(got, {"holder": "core-a", "address": "192.0.2.10", "port": "8083"})

    def test_the_callers_values_are_kept(self):
        rc, got, log = self.run_play(inventory(**{"nj-1": {"site_id": "zagros"}, "core-a": SERVER}),
                                     ["spire_agent_ca_holder=core-a", "spire_agent_server_address=198.51.100.7",
                                      "spire_agent_server_port=9081"])
        self.assertEqual(rc, 0, log)
        self.assertEqual(got, {"holder": "core-a", "address": "198.51.100.7", "port": "9081"})

    def test_two_servers_in_the_site_is_refused(self):
        rc, _, log = self.run_play(inventory(**{"nj-1": {"site_id": "zagros"}, "core-a": SERVER, "core-c": SERVER}))
        self.assertNotEqual(rc, 0)
        self.assertIn("has 2 inventory host(s) with spire_enabled true", log)

    def test_no_server_in_the_site_is_refused(self):
        rc, _, log = self.run_play(inventory(**{"nj-1": {"site_id": "zagros"}, "core-b": {**SERVER, "site_id": "beta"}}))
        self.assertNotEqual(rc, 0)
        self.assertIn("has 0 inventory host(s) with spire_enabled true", log)

    def test_a_loopback_server_address_is_refused(self):
        rc, _, log = self.run_play(inventory(**{"nj-1": {"site_id": "zagros"},
                                                  "core-a": {**SERVER, "spire_server_bind_address": "127.0.0.1"}}))
        self.assertNotEqual(rc, 0)
        self.assertIn("GB-490", log)


if __name__ == "__main__":
    unittest.main()
