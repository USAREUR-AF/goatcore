#!/usr/bin/env python3
"""goat-relay deploys onto a relay host built by relay-server.yml and replaces its relay.

goatbuilder's stand-up phase 7 runs goat-relay-colocated.yml (goat-relay-deploy.yml,
then goat-relay-rathole.yml) on the hosts of the relay inventory. relay-server.yml
installs no certbot deploy hook, so its NetBird relay container kept serving the
certificate it started with after certbot renewed the file. goat-relay-deploy.yml
installs a hook that re-stages the renewed certificate and restarts goat-relay.

Checked, in the play and the role:
  - the goat-relay role removes the NetBird relay container (netbird-relay, same
    port) and its certbot deploy hook after the image is pulled and before
    goat-relay starts, so a deploy that stops earlier leaves that relay serving;
  - a missing container is not an error; any other failure of the removal is;
  - the play reads the public address from instance metadata when the inventory
    gives none, so coturn's external-ip is not the instance's private address;
  - the play leaves its certbot dry run to relay-renewal-proof.yml when told
    (relay_renewal_proof_later), as relay-server.yml did;
  - goat-relay-colocated.yml runs the data plane before the rathole ingress.

Run: python3 -m pytest tests/test_goat_relay_replaces_netbird_relay.py -v
"""
import re
import shutil
import subprocess
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
ANSIBLE = ROOT / "ops/ansible"


def tasks(path):
    return yaml.safe_load(path.read_text())


def names(seq):
    return [t.get("name", "") for t in seq]


class TheRoleReplacesTheNetbirdRelay(unittest.TestCase):
    def setUp(self):
        self.tasks = tasks(ANSIBLE / "roles/goat-relay/tasks/main.yml")
        self.names = names(self.tasks)

    def index(self, prefix):
        hits = [i for i, n in enumerate(self.names) if n.startswith(prefix)]
        self.assertEqual(len(hits), 1, (prefix, self.names))
        return hits[0]

    def test_the_container_and_its_hook_go_after_the_pull_and_before_goat_relay_starts(self):
        pull = self.index("Pull goat-relay image")
        rm = self.index("Replace the NetBird relay container")
        hook = self.index("Remove the NetBird relay container's certbot deploy hook")
        start = self.index("F-027 — run goat-relay container")
        self.assertTrue(pull < rm < hook < start, self.names)

    def test_the_removal_fails_only_on_a_real_error(self):
        t = self.tasks[self.index("Replace the NetBird relay container")]
        self.assertEqual(t["ansible.builtin.command"]["argv"], ["docker", "rm", "-f", "netbird-relay"])
        self.assertIn("No such container", t["failed_when"])
        self.assertIn("rc != 0", t["failed_when"])

    def test_the_hook_removed_is_the_one_relay_server_installs(self):
        t = self.tasks[self.index("Remove the NetBird relay container's certbot deploy hook")]
        self.assertEqual(t["ansible.builtin.file"],
                         {"path": "/etc/letsencrypt/renewal-hooks/deploy/netbird-relay-restart.sh", "state": "absent"})


class ThePlay(unittest.TestCase):
    def setUp(self):
        plays = tasks(ANSIBLE / "goat-relay-deploy.yml")
        self.deploy = next(p for p in plays if p.get("hosts") == "goat_relay_hosts")
        self.pre = self.deploy["pre_tasks"]
        self.pre_names = names(self.pre)

    def test_the_public_ip_comes_from_instance_metadata_when_the_inventory_has_none(self):
        i = next(i for i, n in enumerate(self.pre_names) if n.startswith("Detect public IP from EC2 metadata"))
        detect = self.pre[i]
        self.assertIn("meta-data/public-ipv4", detect["ansible.builtin.shell"])
        self.assertIn("goat_relay_public_ip is not defined", detect["when"])
        setter = self.pre[i + 1]
        self.assertIn("goat_relay_public_ip", setter["ansible.builtin.set_fact"])
        # The role reads it for coturn's external-ip.
        coturn = yaml.safe_load((ANSIBLE / "roles/coturn/defaults/main.yml").read_text())
        self.assertTrue(coturn["coturn_external_ip"].startswith("{{ goat_relay_public_ip"), coturn["coturn_external_ip"])

    def test_the_dry_run_is_left_to_the_proof_play_when_told(self):
        t = next(t for t in self.pre if t.get("name", "").startswith("LE — prove unattended renewal"))
        self.assertIn("not (relay_renewal_proof_later | default(false) | bool)", t["when"])
        self.assertIn("goat_relay_le_dns01 | default(false) | bool", t["when"])

    def test_coturn_comes_with_the_role_when_asked(self):
        roles = [r if isinstance(r, dict) else {"role": r} for r in self.deploy["roles"]]
        self.assertEqual([r["role"] for r in roles], ["goat-relay", "coturn"])
        self.assertIn("deploy_coturn", roles[1]["when"])


class TheColocatedPlay(unittest.TestCase):
    def test_data_plane_then_ingress(self):
        plays = tasks(ANSIBLE / "goat-relay-colocated.yml")
        self.assertEqual([p["ansible.builtin.import_playbook"] for p in plays],
                         ["goat-relay-deploy.yml", "goat-relay-rathole.yml"])

    @unittest.skipUnless(shutil.which("ansible-playbook"), "needs ansible-playbook")
    def test_it_parses(self):
        inv = "localhost,"
        r = subprocess.run(["ansible-playbook", "--syntax-check", "-i", inv, "-e", "target=goat_relay_hosts",
                            "goat-relay-colocated.yml"], cwd=ANSIBLE, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main()
