# SPDX-License-Identifier: Apache-2.0
"""The role's inbound direction (ADR 1327): what it refuses, and what it renders.

The role's assertions are evaluated with Jinja2 as Ansible evaluates them (chainable undefined, the
bool filter and the match test), so a declaration the role must refuse is refused here: stage 0, IPsec
in policy mode, a format with no built adapter, a missing rate ceiling. The adapter's configuration and
the firewall table are rendered from the role's templates. Addresses are documentation ranges. Needs
jinja2 and PyYAML (CI installs both, boundary-and-door.yml).
"""
import copy
import importlib.util
import os
import re
import tomllib
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
ROLE = os.path.join(REPO, "ops", "ansible", "roles", "simple-bn")
UNITS = os.path.join(REPO, "ops", "simple-bn", "systemd")

_spec = importlib.util.spec_from_file_location("simple_bn_ipsec", os.path.join(ROLE, "filter_plugins", "simple_bn_ipsec.py"))
ipsec = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ipsec)

try:
    import jinja2
    import yaml
except ImportError:
    jinja2 = yaml = None

SLOT = "00112233445566778899aabbccddeeff"
INBOUND = {"source_slot": SLOT, "port": 30048, "sender_env": "SBN_IN_SENDER", "format": "asterix:048",
           "sac": 7, "sic": 9, "rate": {"datagrams_per_s": 50, "bytes_per_s": 65536}}


def declaration(direction="inbound", stage=1, **extra):
    d = {"node": "zagros-sbn", "receiver": {"label": "console"}, "direction": direction,
         "encryption": {"stage": stage}, "wireguard": {"interface": "sbn-console", "peer": {"address": "198.51.100.2/30"}},
         "fabric": {"context": "/etc/goat/context"}, "inbound": copy.deepcopy(INBOUND)}
    if direction in ("outbound", "both"):
        d["receiver"]["dest_env"] = "SBN_DEST"
        d["feeds"] = ["radar-a"]
    d.update(extra)
    return d


def _env():
    e = jinja2.Environment(undefined=jinja2.ChainableUndefined, trim_blocks=True, keep_trailing_newline=True,
                           loader=jinja2.FileSystemLoader(os.path.join(ROLE, "templates")))
    e.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).lower() in ("1", "true", "yes", "on")
    e.tests["match"] = lambda v, p: re.match(p, str(v)) is not None
    return e


def _tasks(name):
    with open(os.path.join(ROLE, "tasks", name)) as f:
        return yaml.safe_load(f)


def _task(tasks, name):
    hit = [t for t in tasks if t.get("name") == name]
    assert len(hit) == 1, name
    return hit[0]


def _value(env, text, ctx):
    """A set_fact value: a template string, rendered and read back as Ansible would."""
    out = env.from_string(text).render(**ctx).strip()
    return {"True": True, "False": False}.get(out, out)


def facts(decl, sbn_ipsec=None):
    """The role's direction facts for a declaration, from main.yml's own set_fact."""
    env = _env()
    sf = _task(_tasks("main.yml"), "simple-bn | the link's direction")["ansible.builtin.set_fact"]
    ctx = {"simple_bn": decl}
    out = {k: _value(env, v, ctx) for k, v in sf.items() if k != "_sbn_in_conf"}
    out["_sbn_in_conf"] = decl.get("inbound", {})
    out["_sbn_ipsec"] = sbn_ipsec or {"wanted": False, "errors": [], "conf": {}}
    return out


def failures(task_file, task_name, decl, sbn_ipsec=None):
    """The assertions of one task that do not hold for this declaration."""
    env = _env()
    ctx = dict(facts(decl, sbn_ipsec), simple_bn=decl)
    that = _task(_tasks(task_file), task_name)["ansible.builtin.assert"]["that"]
    return [c for c in that if not env.compile_expression(c, undefined_to_none=False)(**ctx)]


MAIN = ("main.yml", "simple-bn | the declaration is complete")
INB = ("inbound.yml", "simple-bn | inbound - the declaration is complete")


@unittest.skipUnless(jinja2, "jinja2 and PyYAML are not installed")
class Refusals(unittest.TestCase):
    def test_a_complete_inbound_declaration_passes(self):
        for direction in ("inbound", "both"):
            self.assertEqual(failures(*MAIN, declaration(direction)), [], direction)
            self.assertEqual(failures(*INB, declaration(direction)), [], direction)

    def test_an_outbound_declaration_keeps_its_meaning(self):
        d = declaration("outbound", stage=0)
        del d["direction"], d["inbound"]
        f = facts(d)
        self.assertEqual((f["_sbn_out"], f["_sbn_in"]), (True, False))
        self.assertEqual(failures(*MAIN, d), [])
        del d["feeds"]
        self.assertTrue(failures(*MAIN, d), "an outbound link still needs feeds")

    def test_an_inbound_only_link_needs_no_feeds_and_no_receiver_address(self):
        d = declaration("inbound")
        self.assertNotIn("feeds", d)
        self.assertEqual((facts(d)["_sbn_out"], facts(d)["_sbn_in"]), (False, True))
        self.assertEqual(failures(*MAIN, d), [])

    def test_stage_0_is_refused(self):
        for direction in ("inbound", "both"):
            self.assertTrue(failures(*MAIN, declaration(direction, stage=0)), direction)
            self.assertTrue(failures(*INB, declaration(direction, stage=0)), direction)

    def test_an_unknown_direction_is_refused(self):
        self.assertTrue(failures(*MAIN, declaration("sideways")))

    def test_ipsec_in_policy_mode_is_refused_and_route_mode_passes(self):
        d = declaration(stage=2)
        policy = {"wanted": True, "errors": [], "conf": {"mode": "policy"}}
        route = {"wanted": True, "errors": [], "conf": {"mode": "route", "src_addr": "198.51.100.2", "interface": "sbn-xfrm"}}
        self.assertTrue(failures(*INB, d, policy))
        self.assertEqual(failures(*INB, d, route), [])

    def test_each_missing_or_wrong_value_is_refused(self):
        cases = {
            "no rate": {"rate": None},
            "no datagram ceiling": {"rate": {"bytes_per_s": 65536}},
            "no byte ceiling": {"rate": {"datagrams_per_s": 50}},
            "a zero ceiling": {"rate": {"datagrams_per_s": 0, "bytes_per_s": 65536}},
            "a byte ceiling below one datagram": {"rate": {"datagrams_per_s": 50, "bytes_per_s": 65534}},
            "a format with no adapter": {"format": "cot"},
            "a slot that is not 32 hex": {"source_slot": "console"},
            "a privileged port": {"port": 80},
            "no sender": {"sender_env": None},
            "a SAC out of range": {"sac": 256},
        }
        for why, change in cases.items():
            d = declaration()
            for k, v in change.items():
                if v is None:
                    d["inbound"].pop(k, None)
                else:
                    d["inbound"][k] = v
            self.assertTrue(failures(*INB, d), why)

    def test_a_host_without_a_goat_context_is_refused(self):
        d = declaration()
        del d["fabric"]
        self.assertTrue(failures(*INB, d))
        d["inbound"]["context"] = "/etc/goat/context"
        self.assertEqual(failures(*INB, d), [])


@unittest.skipUnless(jinja2, "jinja2 and PyYAML are not installed")
class Rendered(unittest.TestCase):
    def render(self, name, decl, sender="198.51.100.1"):
        ctx = dict(facts(decl), simple_bn=decl, _sbn_in_addr="198.51.100.2", _sbn_in_iface="sbn-console",
                   _sbn_in_sender=sender)
        return _env().get_template(name).render(**ctx)

    def test_the_adapter_listens_on_the_tunnel_address_with_its_checks(self):
        c = tomllib.loads(self.render("ingress.toml.j2", declaration()))
        self.assertEqual(c["context"], "/run/credentials/simple-bn-ingress.service")
        self.assertEqual(c["boundary"], {"node": "zagros-sbn", "label": "console", "encryption": "wireguard",
                                         "status": "/run/simple-bn/ingress.json"})
        (s,) = c["source"]
        self.assertEqual((s["slot"], s["listen"], s["interface"], s["sender"]),
                         (SLOT, "198.51.100.2:30048", "sbn-console", "198.51.100.1"))
        self.assertEqual((s["format"], s["sac"], s["sic"], s["volatile"]), ("asterix:048", 7, 9, False))
        self.assertEqual(s["rate"], {"datagrams_per_s": 50, "bytes_per_s": 65536})

    def test_without_sac_and_sic_none_is_written(self):
        d = declaration(stage=2)
        del d["inbound"]["sac"], d["inbound"]["sic"]
        (s,) = tomllib.loads(self.render("ingress.toml.j2", d))["source"]
        self.assertNotIn("sac", s)
        self.assertNotIn("sic", s)
        self.assertEqual(tomllib.loads(self.render("ingress.toml.j2", d))["boundary"]["encryption"], "ipsec")

    def test_the_firewall_drops_every_other_interface_and_sender(self):
        t = self.render("ingress.nft.j2", declaration())
        self.assertIn("table inet simple_bn_ingress {", t)
        self.assertIn('udp dport 30048 iifname != "sbn-console" counter drop', t)
        self.assertIn("udp dport 30048 meta nfproto ipv6 counter drop", t)
        self.assertIn("udp dport 30048 ip saddr != 198.51.100.1 counter drop", t)
        self.assertNotIn("sport", t)
        self.assertNotIn(" accept", t.split("policy accept;")[1], "the table only drops")
        pinned = self.render("ingress.nft.j2", declaration(), sender="198.51.100.1:5000")
        self.assertIn("udp dport 30048 udp sport != 5000 counter drop", pinned)
        self.assertIn("ip saddr != 198.51.100.1 counter drop", pinned)


@unittest.skipUnless(yaml, "PyYAML is not installed")
class Wiring(unittest.TestCase):
    def test_an_inbound_only_link_never_restarts_the_sender(self):
        with open(os.path.join(ROLE, "handlers", "main.yml")) as f:
            h = {x["name"]: x for x in yaml.safe_load(f)}
        env = _env()
        r = h["restart simple-bn"]
        when = env.compile_expression(r["when"], undefined_to_none=False)
        for out, want in ((False, ["bn-monitor"]), (True, ["simple-bn-sender", "bn-monitor"])):
            self.assertEqual([i for i in r["loop"] if when(item=i, _sbn_out=out)], want, out)
        self.assertEqual(h["restart simple-bn-ingress"]["loop"], ["simple-bn-ingress-firewall", "simple-bn-ingress"])

    def test_the_inbound_tasks_are_included_by_direction(self):
        main = _tasks("main.yml")
        inc = _task(main, "simple-bn | inbound - goat-ingress on the tunnel address")
        self.assertEqual(inc["ansible.builtin.include_tasks"], "inbound.yml")
        self.assertIn("_sbn_in", inc["when"])
        # inbound.yml flushes handlers; the receiver's monitor unit must exist by then.
        names = [t.get("name", "") for t in main]
        self.assertGreater(names.index(inc["name"]), names.index("simple-bn | the receiver's monitor running"))
        gone = _task(main, "simple-bn | inbound removed (outbound only, or absent)")
        self.assertEqual(gone["ansible.builtin.include_tasks"], "inbound-absent.yml")

    def test_the_secret_bearing_files_are_mode_600_and_never_logged(self):
        for t in _tasks("inbound.yml"):
            tpl = t.get("ansible.builtin.template")
            if tpl:
                self.assertEqual(tpl["mode"], "0600", t["name"])
                self.assertIs(t.get("no_log"), True, t["name"])
                self.assertIs(t.get("diff"), False, t["name"])

    def test_the_units_bind_the_adapter_to_its_credentials_and_firewall(self):
        with open(os.path.join(UNITS, "simple-bn-ingress.service")) as f:
            unit = f.read()
        self.assertIn("LoadCredential=ingress.toml:/etc/simple-bn/ingress.toml", unit)
        self.assertIn("--config %d/ingress.toml", unit)
        self.assertIn("Requires=simple-bn-ingress-firewall.service", unit)
        self.assertIn("RuntimeDirectoryPreserve=yes", unit)
        with open(os.path.join(UNITS, "bn-monitor-receiver.service")) as f:
            self.assertIn("--receiver-view", f.read(), "the outside system never sees a slot or a Zenoh key")
        self.assertIn("ExecStartPre=-+/bin/rm -f /run/simple-bn/ingress.json", unit)
        with open(os.path.join(UNITS, "simple-bn-sender.service")) as f:
            sender = f.read()
        self.assertIn("RuntimeDirectoryPreserve=yes", sender, "a sender restart must not remove ingress.json")
        # With the directory kept, a restart still starts from no status document, so the role's
        # check after a restart reads only the new run's.
        self.assertIn("ExecStartPre=-+/bin/rm -f /run/simple-bn/status.json", sender)


class IpsecReader(unittest.TestCase):
    ROUTE = {"initiator": False, "auth": "psk", "psk_env": "SBN_PSK", "our_public_env": "SBN_OURS",
             "remote_id": "gw-lab.example.net", "mode": "route",
             "tunnel_cidr": "198.51.100.0/30", "tunnel_local": "198.51.100.2", "tunnel_remote": "198.51.100.1"}
    ENV = {"gateway": "", "our_public": "203.0.113.10", "psk": "correct-horse-battery-staple-0123", "dest": ""}

    def test_an_inbound_only_link_in_route_mode_needs_no_receiver_address(self):
        d = declaration(stage=2, encryption={"stage": 2, "ipsec": dict(self.ROUTE)})
        out = ipsec.simple_bn_ipsec(d, self.ENV)
        self.assertEqual(out["errors"], [])
        self.assertEqual((out["conf"]["src_addr"], out["conf"]["interface"]), ("198.51.100.2", "sbn-xfrm"))

    def test_a_link_that_sends_still_needs_it(self):
        d = declaration("both", stage=2, encryption={"stage": 2, "ipsec": dict(self.ROUTE)})
        self.assertIn("IPv4 HOST:PORT", " ".join(ipsec.simple_bn_ipsec(d, self.ENV)["errors"]))


if __name__ == "__main__":
    unittest.main()
