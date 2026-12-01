"""mesh-enroll-host.yml records a node by the NetBird peer that holds the node's
WireGuard public key, and only when that peer's address is the one the node
reports, and the peer is this node's: one this enrolment made (not in the
account before the key was minted), or, for a node enrolled before, the one its
own mesh line records, and no other machine's line names it. A node that
reports another peer's key and address takes no record. Every check runs before
anything is written, and the keys recorded under the mesh address are the ones
already recorded for the name the play's session reached the node by, never
what the node prints. The play's conditions are rendered here with the facts a
run would have. All keys and addresses are synthetic."""
import re
import unittest
from pathlib import Path

import jinja2
import yaml

ROOT = Path(__file__).resolve().parents[1]
PLAY = ROOT / "ops/ansible/mesh-enroll-host.yml"
FORM = "mesh-enroll | the node's reported mesh address and WireGuard key are well formed"
READ = "mesh-enroll | the node's NetBird peer id and address, read by its WireGuard key"
ONE = "mesh-enroll | exactly one peer holds the node's key, at the address the node reports, and it is this node's"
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


def env():
    e = jinja2.Environment()
    e.tests["match"] = lambda v, p: re.match(p, str(v)) is not None
    e.filters["select"] = lambda seq: [x for x in seq if x]
    e.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).lower() in ("1", "true", "yes")
    e.filters["extract"] = lambda key, container: container[key]
    return e


def native(e, text, ctx):
    m = re.fullmatch(r"\s*\{\{(.*)\}\}\s*", text, re.S)
    return e.compile_expression(m.group(1).strip())(**ctx) if m else text


def holds(conditions, task_vars=None, **facts):
    e = env()
    ctx = dict(facts)
    for k, v in (task_vars or {}).items():
        ctx[k] = native(e, v, ctx)
    return all(e.compile_expression(c)(**ctx) for c in conditions)


class PeerByKey(unittest.TestCase):
    def facts(self, peer_line, ip="100.127.0.40", enrolled=False, before=("pold",), recorded=None, others=None, host="100.127.0.40"):
        hostvars = {"node-x": {"inventory_hostname": "node-x", "ansible_host": host}}
        if recorded is not None:
            hostvars["node-x"]["netbird_peer_id"] = recorded
        for host, pid in (others or {}).items():
            hostvars[host] = {"inventory_hostname": host, "netbird_peer_id": pid}
        return dict(mesh_enrolled_ip=ip, mesh_enrolled_wg_key=WG, inventory_hostname="node-x",
                    _me_enrolled=enrolled, _me_peers_before={"stdout_lines": list(before)},
                    hostvars=hostvars, groups={"all": list(hostvars)},
                    _me_id_accounts={"stdout_lines": ["acct1"]},
                    _me_peer_id={"stdout_lines": [peer_line]})

    def one(self, **kw):
        t = task(ONE)
        return holds(t["ansible.builtin.assert"]["that"], t.get("vars"), **self.facts(**kw))

    def test_the_peer_is_read_by_the_wireguard_key_not_the_address(self):
        sql = task(READ)["ansible.builtin.command"]["argv"][-1]
        self.assertIn("key = '{{ mesh_enrolled_wg_key }}'", sql)
        self.assertNotIn("ip =", sql)

    def test_the_new_peer_at_the_reported_address_is_recorded(self):
        self.assertTrue(self.one(peer_line='pa "100.127.0.40"'))

    def test_a_node_reporting_another_peers_address_is_refused(self):
        self.assertFalse(self.one(peer_line='pa "100.127.0.41"'))

    def test_no_peer_with_the_key_is_refused(self):
        self.assertFalse(self.one(peer_line=""))

    def test_a_node_reporting_an_existing_peers_key_and_address_is_refused(self):
        # Every peer sees every other peer's key and address: a node that reports
        # both, for a peer already in the account, is not that peer.
        self.assertFalse(self.one(peer_line='pold "100.127.0.40"', before=("pold", "pother")))

    def test_a_node_enrolled_before_is_its_own_recorded_peer_only(self):
        self.assertTrue(self.one(peer_line='pa "100.127.0.40"', enrolled=True, before=(), recorded="pa"))
        self.assertFalse(self.one(peer_line='pa "100.127.0.40"', enrolled=True, before=(), recorded="pb"))
        self.assertFalse(self.one(peer_line='pa "100.127.0.40"', enrolled=True, before=()))

    def test_a_node_enrolled_before_and_reached_on_its_lan_address_is_the_peer_with_its_key(self):
        # A LAN site's own hosts (standup phase 12 on a goatlite) record no peer id;
        # reached on the LAN address their pinned host key names, a second run passes.
        self.assertTrue(self.one(peer_line='pa "100.127.0.40"', enrolled=True, before=("pa",), host="192.0.2.10"))
        # Reached on a mesh address, which another peer may have held: the record decides.
        self.assertFalse(self.one(peer_line='pa "100.127.0.40"', enrolled=True, before=("pa",), host="100.127.0.40"))
        # A record that names another peer is never overruled by the LAN address.
        self.assertFalse(self.one(peer_line='pa "100.127.0.40"', enrolled=True, before=("pa",), recorded="pb", host="192.0.2.10"))
        # Another machine's line naming the peer still refuses.
        self.assertFalse(self.one(peer_line='pa "100.127.0.40"', enrolled=True, before=("pa",), host="192.0.2.10", others={"node-y": "pa"}))

    def test_a_disconnected_node_enrolled_again_keeps_its_recorded_peer(self):
        # Not connected, so the play enrols it again; netbird up brings back the
        # same peer, which was in the account before: its own recorded peer passes.
        self.assertTrue(self.one(peer_line='pa "100.127.0.40"', enrolled=False, before=("pa",), recorded="pa"))
        self.assertFalse(self.one(peer_line='pa "100.127.0.40"', enrolled=False, before=("pa",), recorded="pb"))

    def test_the_keys_come_from_the_name_the_session_reached_the_node_by(self):
        t = task("mesh-enroll | the keys recorded for the name this session reached the node by")
        e = env()
        name = t["ansible.builtin.command"]["argv"][-1]
        for facts, want in (({"ansible_host": "192.0.2.9"}, "192.0.2.9"),
                            ({"ansible_host": "192.0.2.9", "ansible_port": 2222}, "[192.0.2.9]:2222"),
                            ({"ansible_host": "192.0.2.9", "ansible_port": "22"}, "192.0.2.9"),
                            ({}, "node-x")):
            ctx = {"inventory_hostname": "node-x", **facts}
            e.filters["int"] = lambda v: int(v)
            ctx["_addr"] = native(e, t["vars"]["_addr"].replace("default(inventory_hostname)", "default(inventory_hostname)"), ctx) if "ansible_host" in facts else "node-x"
            ctx["_port"] = int(facts.get("ansible_port", 22))
            self.assertEqual(native(e, name, ctx), want, facts)

    def test_a_peer_another_machines_line_names_is_refused(self):
        self.assertFalse(self.one(peer_line='pa "100.127.0.40"', others={"node-y": "pa"}))
        self.assertTrue(self.one(peer_line='pa "100.127.0.40"', others={"node-y": "pz"}))

    def test_every_check_runs_before_anything_is_written_and_no_node_output_is_recorded(self):
        names = [t.get("name", "") for play in yaml.safe_load(PLAY.read_text()) for t in walk(play.get("tasks"))]
        record = names.index("mesh-enroll | record those keys under the node's mesh address")
        for n in (FORM, READ, ONE, "mesh-enroll | the node's peer id"):
            self.assertLess(names.index(n), record, n)
        rec = task("mesh-enroll | record those keys under the node's mesh address")["ansible.builtin.command"]
        self.assertEqual(rec["stdin"], "{{ _me_session_keys.stdout }}")
        self.assertNotIn("--add-types", rec["argv"])
        self.assertEqual(rec["argv"][-1], "{{ mesh_enrolled_ip }}")
        self.assertNotIn("/etc/ssh/ssh_host_", PLAY.read_text())
        keys = task("mesh-enroll | the keys recorded for the name this session reached the node by")
        self.assertEqual(keys["ansible.builtin.command"]["argv"][2], "keys")
        self.assertEqual(keys["delegate_to"], "localhost")
        self.assertLess(names.index("mesh-enroll | the account's peers before this enrolment"),
                        names.index("mesh-enroll | mint a single-use setup key (one use, one hour)"))

    def test_a_key_that_is_not_a_wireguard_key_never_reaches_the_query(self):
        that = task(FORM)["ansible.builtin.assert"]["that"]
        self.assertTrue(holds(that, mesh_enrolled_ip="100.127.0.40", mesh_enrolled_wg_key=WG))
        for bad in ("", "x' OR '1'='1", WG[:-2] + "=="):
            self.assertFalse(holds(that, mesh_enrolled_ip="100.127.0.40", mesh_enrolled_wg_key=bad), bad)


if __name__ == "__main__":
    unittest.main()
