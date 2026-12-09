#!/usr/bin/env python3
"""signal-a publishes :10000 on loopback, this host's mesh IP and its wg-cp0
address, never on every address (ops/compose/mgmt-host/docker-compose.yml,
ops/ansible/tasks/signal-grpc-bind.yml).

The compose half reads the file. The Ansible half runs the task file through a
real ansible-playbook on localhost and reads the .env it writes; it skips
without ansible-playbook unless GOAT_TEST_REQUIRE_ANSIBLE=1.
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
COMPOSE = ROOT / "ops/compose/mgmt-host/docker-compose.yml"
TASKS = ROOT / "ops/ansible/tasks/signal-grpc-bind.yml"
PLAYS = ("mgmt-host.yml", "signal-federation-transport.yml", "traefik-acme.yml")

PLAY = """
- hosts: all
  gather_facts: false
  tasks:
    - ansible.builtin.include_tasks: "{{ tasks_file }}"
"""


def published(env):
    """The host addresses signal-a's three :10000 entries publish on with this .env."""
    ports = yaml.safe_load(COMPOSE.read_text())["services"]["signal-a"]["ports"]
    out = []
    for p in (str(p) for p in ports if str(p).endswith(":10000")):
        host = p.rsplit(":", 2)[0]
        if host.startswith("${"):
            name, default = host[2:-1].split(":-")
            host = env.get(name) or default
        out.append(host)
    return out


def require(case):
    if shutil.which("ansible-playbook"):
        return
    if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
        case.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is missing")
    case.skipTest("needs ansible-playbook")


class Compose(unittest.TestCase):
    def test_signal_ports_are_named_addresses(self):
        ports = yaml.safe_load(COMPOSE.read_text())["services"]["signal-a"]["ports"]
        grpc = [p for p in ports if str(p).endswith(":10000")]
        self.assertEqual(grpc, [
            "127.0.0.1:10000:10000",
            "${SIGNAL_GRPC_BIND_MESH:-127.0.0.2}:10000:10000",
            "${SIGNAL_GRPC_BIND_WG_CP0:-127.0.0.3}:10000:10000",
        ])

    def test_every_play_delivering_the_compose_file_to_signal_a_includes_the_bind(self):
        for play in PLAYS:
            text = (ROOT / "ops/ansible" / play).read_text()
            self.assertIn("src: ../compose/mgmt-host/docker-compose.yml", text, play)
            self.assertIn("tasks/signal-grpc-bind.yml", text, play)


class Bind(unittest.TestCase):
    # A federating host: its addresses are dialled by its peers.
    BASE = {"federation_peers_for_a": "100.127.0.9:10000", "federation_peers_for_b": "100.127.0.9:10000"}

    def run_tasks(self, host_vars, others=None):
        """(returncode, output, {key: value} from the written .env).

        others: {host: vars} for further inventory hosts; the play runs on
        mgmt-zagros-01 only and reads their vars through hostvars."""
        host_vars = dict(self.BASE, **host_vars)
        require(self)
        with tempfile.TemporaryDirectory() as t:
            t = Path(t)
            (t / "play.yml").write_text(PLAY)
            (t / ".env").write_text("OTHER=kept\nSIGNAL_GRPC_BIND_MESH=203.0.113.9\n")
            inv = {"all": {"hosts": {"mgmt-zagros-01": dict(
                {"ansible_connection": "local", "ansible_python_interpreter": "auto_silent"}, **host_vars)}}}
            inv["all"]["hosts"].update(others or {})
            (t / "inv.yml").write_text(json.dumps(inv))
            e = {k: v for k, v in os.environ.items() if not k.startswith("ANSIBLE_")}
            e.update({"ANSIBLE_CONFIG": str(t / "none.cfg"), "ANSIBLE_LOCAL_TEMP": str(t / "tmp"),
                      "ANSIBLE_HOME": str(t / "home"), "ANSIBLE_NOCOLOR": "1"})
            r = subprocess.run(["ansible-playbook", "-i", str(t / "inv.yml"), str(t / "play.yml"),
                                "--limit", "mgmt-zagros-01",
                                "-e", f"tasks_file={TASKS}", "-e", f"compose_dir={t}"],
                               capture_output=True, text=True, env=e, timeout=300)
            vals = dict(line.split("=", 1) for line in (t / ".env").read_text().splitlines() if "=" in line)
            return r.returncode, r.stdout + r.stderr, vals

    def ok(self, host_vars, others=None):
        rc, out, vals = self.run_tasks(host_vars, others)
        self.assertEqual(rc, 0, out)
        self.assertEqual(vals["OTHER"], "kept")
        self.assertEqual(len(set(published(vals))), 3, published(vals))
        return vals

    def refused(self, host_vars):
        rc, out, _ = self.run_tasks(host_vars)
        self.assertNotEqual(rc, 0, out)
        self.assertIn("never on 0.0.0.0", out)

    def test_mesh_and_wg_cp0(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1",
                        "signal_uri": "198.18.0.1:10000"})
        self.assertEqual(vals["SIGNAL_GRPC_BIND_MESH"], "100.127.0.1")
        self.assertEqual(vals["SIGNAL_GRPC_BIND_WG_CP0"], "198.18.0.1")

    def test_router_b_takes_mesh_ip_b(self):
        vals = self.ok({"router_role": "B", "mesh_ip_a": "100.127.0.1", "mesh_ip_b": "100.127.0.2"})
        self.assertEqual(vals["SIGNAL_GRPC_BIND_MESH"], "100.127.0.2")
        self.assertEqual(vals["SIGNAL_GRPC_BIND_WG_CP0"], "127.0.0.3")

    def test_host_not_on_netbird_binds_wg_cp0_only(self):
        vals = self.ok({"mesh_ip_a": "TBD", "wg_cp0_client_address": "198.18.0.5"})
        self.assertEqual(vals["SIGNAL_GRPC_BIND_MESH"], "127.0.0.2")
        self.assertEqual(vals["SIGNAL_GRPC_BIND_WG_CP0"], "198.18.0.5")

    def test_host_without_wg_cp0_publishes_each_address_once(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1"})
        self.assertEqual(published(vals), ["127.0.0.1", "100.127.0.1", "127.0.0.3"])

    def test_mesh_and_wg_cp0_on_one_address_publish_it_once(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "100.127.0.1"})
        self.assertEqual(published(vals), ["127.0.0.1", "100.127.0.1", "127.0.0.3"])

    def test_signal_uri_through_traefik_is_not_checked(self):
        self.ok({"mesh_ip_a": "100.127.0.1", "signal_uri": "netbird.zagros.example:443"})

    def test_federating_host_with_tbd_is_loopback_only(self):
        vals = self.ok({"mesh_ip_a": "TBD"})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "127.0.0.3"])

    def test_refuses_neither_address_without_a_placeholder(self):
        self.refused({})

    def test_refuses_an_empty_address_without_a_placeholder(self):
        self.refused({"mesh_ip_a": "", "wg_cp0_client_address": ""})

    def test_federating_host_with_a_tbd_placeholder_is_loopback_only(self):
        vals = self.ok({"mesh_ip_a": "TBD_MESH_IP_A", "wg_cp0_client_address": "TBD_WG"})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "127.0.0.3"])

    def test_refuses_every_address(self):
        self.refused({"mesh_ip_a": "0.0.0.0"})

    def test_refuses_a_name(self):
        self.refused({"mesh_ip_a": "mgmt-zagros-01.mesh.example"})

    def test_refuses_signal_uri_on_an_unbound_address(self):
        self.refused({"mesh_ip_a": "100.127.0.1", "signal_uri": "198.18.0.1:10000"})

    def test_refuses_a_name_on_signal_uri_10000(self):
        self.refused({"mesh_ip_a": "100.127.0.1", "signal_uri": "signal.zagros.example:10000"})

    def test_signal_uri_on_loopback_10000(self):
        self.ok({"mesh_ip_a": "100.127.0.1", "signal_uri": "127.0.0.1:10000"})

    def test_no_write_when_the_play_renders_env_itself(self):
        rc, out, vals = self.run_tasks({"mesh_ip_a": "100.127.0.1", "signal_grpc_bind_write_env": False})
        self.assertEqual(rc, 0, out)
        self.assertEqual(vals["SIGNAL_GRPC_BIND_MESH"], "203.0.113.9")
        self.assertNotIn("SIGNAL_GRPC_BIND_WG_CP0", vals)



class BindNotFederating(Bind):
    """Federation off: :10000 stays on loopback unless signal_uri dials an address on it."""
    BASE = {}

    def test_federation_off_signal_uri_through_traefik_is_loopback_only(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1",
                        "signal_uri": "netbird.zagros.example:443"})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "127.0.0.3"])

    def test_federation_off_router_b_is_loopback_only(self):
        vals = self.ok({"router_role": "B", "mesh_ip_a": "100.127.0.1", "mesh_ip_b": "100.127.0.2",
                        "signal_uri": "netbird.zagros.example:443"})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "127.0.0.3"])

    def test_federation_off_neither_address_is_accepted(self):
        vals = self.ok({"mesh_ip_a": "TBD"})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "127.0.0.3"])

    def test_federation_off_signal_uri_on_the_mesh_publishes_the_mesh_only(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1",
                        "signal_uri": "100.127.0.1:10000"})
        self.assertEqual(published(vals), ["127.0.0.1", "100.127.0.1", "127.0.0.3"])

    def test_federation_off_signal_uri_on_wg_cp0_publishes_wg_cp0_only(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1",
                        "signal_uri": "198.18.0.1:10000"})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "198.18.0.1"])

    def test_federation_ingress_publishes_both(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1",
                        "signal_federation_ingress_enabled": True})
        self.assertEqual(published(vals), ["127.0.0.1", "100.127.0.1", "198.18.0.1"])

    def test_federation_proxy_publishes_both(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1",
                        "signal_federation_proxy_enabled": True})
        self.assertEqual(published(vals), ["127.0.0.1", "100.127.0.1", "198.18.0.1"])

    def test_another_hosts_proxy_dialling_the_mesh_publishes_the_mesh_only(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1",
                        "signal_uri": "netbird.zagros.example:443"},
                       {"mgmt-zagros-02": {"signal_federation_proxy_enabled": True,
                                           "federation_peer_mesh_addr": "100.127.0.1:10000"}})
        self.assertEqual(published(vals), ["127.0.0.1", "100.127.0.1", "127.0.0.3"])

    def test_another_hosts_peer_list_dialling_wg_cp0_publishes_wg_cp0_only(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1"},
                       {"mgmt-zagros-02": {"federation_peers_for_a": "100.127.0.7:10000, 198.18.0.1:10000"}})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "198.18.0.1"])

    def test_another_host_dialling_someone_else_keeps_loopback_only(self):
        vals = self.ok({"mesh_ip_a": "100.127.0.1", "wg_cp0_client_address": "198.18.0.1"},
                       {"mgmt-zagros-02": {"federation_peer_mesh_addr": "100.127.0.9:10000",
                                           "federation_peers_for_a": "federation-proxy:10001",
                                           "federation_peers_for_b": "{{ mesh_ip_a }}:10000"}})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "127.0.0.3"])

    def test_tbd_placeholder_counts_as_unset(self):
        vals = self.ok({"mesh_ip_a": "TBD_MESH_IP_A", "wg_cp0_client_address": "TBD_WG"})
        self.assertEqual(published(vals), ["127.0.0.1", "127.0.0.2", "127.0.0.3"])

    # Inherited federating-host cases do not apply without peers.
    test_mesh_and_wg_cp0 = test_router_b_takes_mesh_ip_b = None
    test_host_not_on_netbird_binds_wg_cp0_only = test_host_without_wg_cp0_publishes_each_address_once = None
    test_mesh_and_wg_cp0_on_one_address_publish_it_once = None
    test_refuses_neither_address_without_a_placeholder = None
    test_refuses_an_empty_address_without_a_placeholder = None


if __name__ == "__main__":
    unittest.main()
