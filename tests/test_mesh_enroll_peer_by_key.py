"""mesh-enroll-host.yml records a node by the NetBird peer that holds the node's
WireGuard public key, and only when that peer's address is the one the node
reports: a node that reports another peer's address takes no record. The
play's conditions are rendered here with the facts a run would have. All keys
and addresses are synthetic."""
import re
import unittest
from pathlib import Path

import jinja2
import yaml

ROOT = Path(__file__).resolve().parents[1]
PLAY = ROOT / "ops/ansible/mesh-enroll-host.yml"
FORM = "mesh-enroll | the node's reported mesh address and WireGuard key are well formed"
READ = "mesh-enroll | the node's NetBird peer id and address, read by its WireGuard key"
ONE = "mesh-enroll | exactly one peer holds the node's key, at the address the node reports"
WG = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="


def walk(tasks):
    for t in tasks or []:
        yield t
        for key in ("block", "rescue", "always"):
            yield from walk(t.get(key))


def task(name):
    for play in yaml.safe_load(PLAY.read_text()):
        for t in walk(play.get("tasks")):
            if t.get("name") == name:
                return t
    raise AssertionError(f"no task named {name!r}")


def holds(conditions, **facts):
    env = jinja2.Environment()
    env.tests["match"] = lambda v, p: re.match(p, str(v)) is not None
    env.filters["select"] = lambda seq: [x for x in seq if x]
    return all(env.compile_expression(c)(**facts) for c in conditions)


class PeerByKey(unittest.TestCase):
    def facts(self, peer_line, ip="100.127.0.40"):
        return dict(mesh_enrolled_ip=ip, mesh_enrolled_wg_key=WG,
                    _me_id_accounts={"stdout_lines": ["acct1"]},
                    _me_peer_id={"stdout_lines": [peer_line]})

    def test_the_peer_is_read_by_the_wireguard_key_not_the_address(self):
        sql = task(READ)["ansible.builtin.command"]["argv"][-1]
        self.assertIn("key = '{{ mesh_enrolled_wg_key }}'", sql)
        self.assertNotIn("ip =", sql)

    def test_the_peer_at_the_reported_address_is_recorded(self):
        self.assertTrue(holds(task(ONE)["ansible.builtin.assert"]["that"], **self.facts('pa "100.127.0.40"')))

    def test_a_node_reporting_another_peers_address_is_refused(self):
        self.assertFalse(holds(task(ONE)["ansible.builtin.assert"]["that"], **self.facts('pa "100.127.0.41"')))

    def test_no_peer_with_the_key_is_refused(self):
        self.assertFalse(holds(task(ONE)["ansible.builtin.assert"]["that"], **self.facts("")))

    def test_a_key_that_is_not_a_wireguard_key_never_reaches_the_query(self):
        that = task(FORM)["ansible.builtin.assert"]["that"]
        self.assertTrue(holds(that, mesh_enrolled_ip="100.127.0.40", mesh_enrolled_wg_key=WG))
        for bad in ("", "x' OR '1'='1", WG[:-2] + "=="):
            self.assertFalse(holds(that, mesh_enrolled_ip="100.127.0.40", mesh_enrolled_wg_key=bad), bad)


if __name__ == "__main__":
    unittest.main()
