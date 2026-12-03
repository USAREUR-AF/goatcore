#!/usr/bin/env python3
"""ops/scripts/spire-mesh-rule-check.py: the live NetBird policy a site's mesh
attestation path needs (ADR 1164; GB-491).

When a site publishes its SPIRE server's attestation port on the server's mesh
address (spire_server_bind_on_mesh), join-node runs this check against the live
NetBird policy before a network-jump machine attests. It passes only when:
  (a) a rule's sources are this site's network-jump peers alone and its
      destination is the site's SPIRE server peer alone; no rule pairs the
      program-wide NETWORK-JUMP and INFRA groups; no other peer reaches the
      server on the port;
  (b) that rule is tcp, the port alone, one-way, and nothing reaches toward a
      network-jump peer.
With the switch turned off (--absent) the check passes only when no enabled rule
lets this site's network-jump peers reach the server on the port any longer (c).

Each case is a policy set as the management API returns it (GET /api/peers,
/api/groups, /api/policies), judged by the script's own function. The token is
read from the environment variable named on the command line, never from argv,
and never printed.

    python3 -m pytest -q tests/test_spire_mesh_rule_check.py
"""
import copy
import importlib.util
import io
import sys
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("spire_mesh_rule_check", ROOT / "ops/scripts/spire-mesh-rule-check.py")
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)

JUMP, OTHER_JUMP, SERVER, CORE = "100.127.0.21", "100.127.0.31", "100.127.0.10", "100.127.0.11"
PEERS = [
    {"id": "p-jump", "ip": JUMP, "name": "zagros-b-jump-1"},
    {"id": "p-other-jump", "ip": OTHER_JUMP, "name": "zagros-c-jump-1"},
    {"id": "p-server", "ip": SERVER, "name": "zagros-b-core-1"},
    {"id": "p-core", "ip": CORE, "name": "zagros-b-core-2"},
]
GROUPS = [
    {"id": "g-jump-b", "name": "zagros-b · NETWORK-JUMP", "peers": [{"id": "p-jump"}]},
    {"id": "g-jump-all", "name": "NETWORK-JUMP", "peers": [{"id": "p-jump"}, {"id": "p-other-jump"}]},
    {"id": "g-jump-only-b", "name": "NETWORK-JUMP", "peers": [{"id": "p-jump"}]},
    {"id": "g-server-b", "name": "zagros-b · SPIRE-SERVER", "peers": [{"id": "p-server"}]},
    {"id": "g-infra-b", "name": "zagros-b · INFRA", "peers": [{"id": "p-server"}, {"id": "p-core"}]},
    {"id": "g-infra", "name": "INFRA", "peers": [{"id": "p-server"}]},
]


def rule(**kw):
    r = {"name": "attest", "enabled": True, "action": "accept", "bidirectional": False,
         "protocol": "tcp", "ports": ["8081"], "sources": [{"id": "g-jump-b"}],
         "destinations": [{"id": "g-server-b"}]}
    r.update(kw)
    return r


def policy(*rules, enabled=True, name="zagros-b · NETWORK-JUMP -> SPIRE-SERVER attestation"):
    return {"id": f"pol-{len(rules)}", "name": name, "enabled": enabled, "rules": list(rules)}


def judge(policies):
    return check.judge(PEERS, GROUPS, policies, jump_ips=[JUMP], server_ip=SERVER, port=8081)


class Judge(unittest.TestCase):
    def passes(self, policies):
        self.assertEqual(judge(policies), [])

    def fails(self, policies, *words):
        problems = judge(policies)
        self.assertTrue(problems, "passed")
        text = "\n".join(problems)
        for w in words:
            self.assertIn(w, text)

    def test_the_scoped_one_way_rule_passes(self):
        self.passes([policy(rule())])

    def test_a_peer_destination_resource_passes(self):
        self.passes([policy(rule(destinations=[], destinationResource={"id": "p-server", "type": "peer"}))])

    def test_no_rule_is_refused(self):
        self.fails([], "no enabled rule")

    def test_a_disabled_rule_or_policy_is_no_rule(self):
        self.fails([policy(rule(enabled=False))], "no enabled rule")
        self.fails([policy(rule(), enabled=False)], "no enabled rule")

    # (a) scoped to this site.
    def test_a_destination_beyond_the_server_is_refused(self):
        self.fails([policy(rule(destinations=[{"id": "g-infra-b"}]))], "100.127.0.11")

    def test_another_sites_jump_peer_as_source_is_refused(self):
        self.fails([policy(rule(sources=[{"id": "g-jump-all"}]))], "100.127.0.31")

    def test_the_program_wide_pair_is_refused_even_holding_only_this_sites_peers(self):
        self.fails([policy(rule(sources=[{"id": "g-jump-only-b"}], destinations=[{"id": "g-infra"}]))],
                   "program-wide")

    def test_another_peer_reaching_the_port_is_refused(self):
        other = policy(rule(name="core mesh", sources=[{"id": "g-infra-b"}], destinations=[{"id": "g-infra-b"}],
                            protocol="all", ports=[]), name="zagros-b · INFRA <-> INFRA")
        self.fails([policy(rule()), other], "100.127.0.11", "INFRA <-> INFRA")

    def test_a_rule_from_the_server_to_itself_is_not_another_peer(self):
        own = policy(rule(name="self", sources=[{"id": "g-server-b"}]), name="zagros-b · server self")
        self.passes([policy(rule()), own])

    # (b) tcp, the port alone, one-way, nothing toward NETWORK-JUMP.
    def test_bidirectional_is_refused(self):
        self.fails([policy(rule(bidirectional=True))], "bidirectional")

    def test_another_port_beside_it_is_refused(self):
        self.fails([policy(rule(ports=["8081", "22"]))], "8081 alone")

    def test_a_port_range_is_refused(self):
        self.fails([policy(rule(ports=[], port_ranges=[{"start": 8000, "end": 8100}]))], "8081 alone")

    def test_all_protocols_is_refused(self):
        self.fails([policy(rule(protocol="all", ports=[]))], "8081 alone")

    def test_anything_toward_a_network_jump_peer_is_refused(self):
        toward = policy(rule(name="to jump", sources=[{"id": "g-infra-b"}], destinations=[{"id": "g-jump-b"}],
                             ports=["22"]), name="zagros-b · INFRA -> NETWORK-JUMP")
        self.fails([policy(rule()), toward], "toward", "100.127.0.21")

    def test_a_drop_rule_is_not_reach(self):
        drop = policy(rule(name="drop", action="drop", sources=[{"id": "g-infra-b"}], destinations=[{"id": "g-jump-b"}]),
                      name="zagros-b · drop")
        self.passes([policy(rule()), drop])

    def test_group_ids_or_objects_both_read(self):
        self.passes([policy(rule(sources=["g-jump-b"], destinations=["g-server-b"]))])


class Absent(unittest.TestCase):
    """(c): with the switch off, the rule is gone from the live policy."""

    def absent(self, policies):
        return check.judge_absent(PEERS, GROUPS, policies, jump_ips=[JUMP], server_ip=SERVER, port=8081)

    def test_no_rule_passes(self):
        self.assertEqual(self.absent([]), [])

    def test_the_scoped_rule_left_in_place_is_refused(self):
        problems = self.absent([policy(rule())])
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("rule 'attest'", problems[0])
        self.assertIn("spire_server_bind_on_mesh is off", problems[0])

    def test_a_disabled_rule_or_policy_passes(self):
        self.assertEqual(self.absent([policy(rule(enabled=False))]), [])
        self.assertEqual(self.absent([policy(rule(), enabled=False)]), [])

    def test_a_rule_on_another_port_or_a_drop_passes(self):
        self.assertEqual(self.absent([policy(rule(ports=["22"]))]), [])
        self.assertEqual(self.absent([policy(rule(action="drop"))]), [])

    def test_a_program_wide_or_bidirectional_reach_is_refused(self):
        wide = rule(name="wide", sources=[{"id": "g-jump-all"}], destinations=[{"id": "g-infra"}])
        self.assertTrue(self.absent([policy(wide)]))
        back = rule(name="back", sources=[{"id": "g-server-b"}], destinations=[{"id": "g-jump-b"}], bidirectional=True)
        self.assertTrue(self.absent([policy(back)]))


class Main(unittest.TestCase):
    """The token is taken from the environment variable named, never argv, never printed."""
    TOKEN = "TOKEN-SENTINEL-7a1c"

    def run_main(self, env, fetched, extra=()):
        calls = []

        def fake_get(url, token, site=""):
            calls.append((url, token))
            return copy.deepcopy(fetched[url.rsplit("/api/", 1)[1]])

        old_get, old_env = check.get, dict(check.os.environ)
        check.get = fake_get
        check.os.environ.clear()
        check.os.environ.update(env)
        out, err = io.StringIO(), io.StringIO()
        argv = ["spire-mesh-rule-check.py", "zagros-b", "--url", "https://mgmt.zagros.example.org",
                "--token-env", "ZAGROS_NB_API_TOKEN", "--jump-ip", JUMP, "--server-ip", SERVER, *extra]
        try:
            sys.argv = argv
            with redirect_stdout(out), redirect_stderr(err):
                rc = check.main()
        finally:
            check.get = old_get
            check.os.environ.clear()
            check.os.environ.update(old_env)
        return rc, out.getvalue() + err.getvalue(), calls, argv

    def test_reads_with_the_token_from_the_environment_and_never_prints_it(self):
        fetched = {"peers": PEERS, "groups": GROUPS, "policies": [policy(rule(bidirectional=True))]}
        rc, text, calls, argv = self.run_main({"ZAGROS_NB_API_TOKEN": self.TOKEN}, fetched)
        self.assertEqual(rc, 1, text)
        self.assertIn("GB-491", text)
        self.assertNotIn(self.TOKEN, text)
        self.assertNotIn(self.TOKEN, " ".join(argv))
        self.assertEqual(sorted(u.rsplit("/api/", 1)[1] for u, _ in calls), ["groups", "peers", "policies"])
        self.assertTrue(all(t == self.TOKEN for _, t in calls))

    def test_passes_on_the_scoped_rule(self):
        fetched = {"peers": PEERS, "groups": GROUPS, "policies": [policy(rule())]}
        rc, text, _, _ = self.run_main({"ZAGROS_NB_API_TOKEN": self.TOKEN}, fetched)
        self.assertEqual(rc, 0, text)

    def test_absent_passes_with_no_rule_and_refuses_the_rule_left_in_place(self):
        env = {"ZAGROS_NB_API_TOKEN": self.TOKEN}
        rc, text, _, _ = self.run_main(env, {"peers": PEERS, "groups": GROUPS, "policies": []}, ["--absent"])
        self.assertEqual(rc, 0, text)
        rc, text, _, _ = self.run_main(env, {"peers": PEERS, "groups": GROUPS, "policies": [policy(rule())]},
                                       ["--absent"])
        self.assertEqual(rc, 1, text)
        self.assertIn("GB-491", text)
        self.assertIn("rule 'attest'", text)
        self.assertNotIn(self.TOKEN, text)

    def test_an_empty_token_is_undecided_and_reads_nothing(self):
        rc, text, calls, _ = self.run_main({}, {})
        self.assertEqual(rc, 2, text)
        self.assertEqual(calls, [])
        self.assertIn("GB-491", text)

    def test_a_server_or_jump_address_not_among_the_peers_is_undecided(self):
        peers = [p for p in PEERS if p["ip"] != SERVER]
        rc, text, _, _ = self.run_main({"ZAGROS_NB_API_TOKEN": self.TOKEN},
                                       {"peers": peers, "groups": GROUPS, "policies": [policy(rule())]})
        self.assertEqual(rc, 2, text)
        self.assertIn(SERVER, text)


if __name__ == "__main__":
    unittest.main()
