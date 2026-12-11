#!/usr/bin/env python3
"""A LAN goatlite that names the box's mesh address serves only enrollment on the LAN
(docs/design/lan-front-door.md, "A goatlite serving enrollment only").

Without lite.mesh_ip: mesh_ip_a is the LAN address, lan_front_door_full_surface is
set, the LAN zone answers every name with the LAN address, and there is no mesh
zone. With lite.mesh_ip: mesh_ip_a is the mesh address, the switch is absent, the
LAN zone answers the enrollment names with the LAN address and every other name
with the mesh address, the mesh zone (mesh CoreDNS on mesh_ip_a:5353, the peers'
nameserver) answers every service name with the mesh address and the enrollment
apex with the LAN address, the data router listens on the mesh address alone and
its leaf names it alone, and the mgmt-identity leaf names both addresses. An enrolled peer resolves through the mesh zone, so every name it
signs in through leads it to a router that admits the mesh. A mesh_ip outside
NetBird's range, or beside lite.internet, is refused.

Run: python3 -m pytest tests/test_goatlite_render_mesh_ip.py
"""
import importlib.util
import ipaddress
from pathlib import Path
import re
import sys
import tempfile
import unittest
from urllib.parse import urlsplit

import jinja2
import yaml

ROOT = Path(__file__).resolve().parents[1]
TEMPLATE = ROOT / "ops/ansible/templates/lan-traefik/lan-mgmt-dynamic.yml.j2"
spec = importlib.util.spec_from_file_location("goatlite_render", ROOT / "ops/scripts/goatlite-render.py")
render = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = render
spec.loader.exec_module(render)

SITE, LAN, MESH = "zagros", "192.0.2.50", "100.80.1.2"
ZONE = f"{SITE}.lan"
ENROLLMENT = {f"mgmt-{SITE}-01", f"mgmt-{SITE}-01.{ZONE}", f"netbird.{ZONE}",
              f"auth.{SITE}.{ZONE}", f"oauth2.{SITE}.{ZONE}"}


def facts(**lite_extra):
    key = tempfile.NamedTemporaryFile("w", suffix=".pub", delete=False)
    key.write("placeholder\n")
    key.close()
    lite = {"name": SITE, "host": LAN, "ssh_user": "ubuntu", "admin": "admin@example.org",
            "ssh_pubkey": key.name, **lite_extra}
    cfg = tempfile.NamedTemporaryFile("w", suffix=".yaml", delete=False)
    yaml.safe_dump({"schema": "goatbuilder/v1", "preset": "lite", "lite": lite}, cfg)
    cfg.close()
    return render.facts(render.load_config(Path(cfg.name), SITE))


def records(text):
    out = {}
    for line in text.splitlines():
        if line and not line.startswith("#"):
            ip, *names = line.split()
            out.update({n: ip for n in names})
    return out


def sans(f):
    doc = yaml.safe_load(render.manifest_yaml(f))
    return {leaf["name"]: leaf.get("sans", []) for leaf in doc.get("leaves") or doc.get("certs")}


def routers(gv):
    """The rendered LAN front door for these group_vars: (allowlist sources per router, rules)."""
    env = jinja2.Environment(undefined=jinja2.StrictUndefined)
    env.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).lower() in ("1", "true", "yes", "on")
    env.filters["mandatory"] = lambda v, msg=None: v
    env.filters["regex_replace"] = lambda v, pat, rep: re.sub(pat, rep, v)
    env.filters["urlsplit"] = lambda v, part: getattr(urlsplit(v), part)
    tvars = {"site_id": SITE, "site_dns_zone": gv["site_dns_zone"], "tls_root": "/etc/goat/tls",
             "lan_allowlist_cidr": "192.0.2.0/24", "public_mgmt_fqdn": gv["public_mgmt_fqdn"],
             "mgmt_docker_network_subnet": "172.30.0.0/24"}
    if gv.get("lan_front_door_full_surface"):
        tvars["lan_front_door_full_surface"] = True
    http = yaml.safe_load(env.from_string(TEMPLATE.read_text()).render(**tvars))["http"]
    return http


def admits(http, router, source):
    lists = [http["middlewares"][m]["ipAllowList"]["sourceRange"]
             for m in router.get("middlewares") or [] if "ipAllowList" in http["middlewares"].get(m, {})]
    return all(any(ipaddress.ip_address(source) in ipaddress.ip_network(c) for c in l) for l in lists)


def compose_ports(**v):
    """The data router's published ports: the `ports:` block of the goat-zenoh role's
    compose template, up to the REST plugin's line, rendered with these values."""
    text = (ROOT / "ops/ansible/roles/goat-zenoh/templates/docker-compose.yml.j2").read_text()
    start = text.index("    ports:\n")
    end = text.index("      # REST plugin", start)
    env = jinja2.Environment()
    env.filters["bool"] = lambda x: x if isinstance(x, bool) else str(x).lower() in ("1", "true", "yes", "on")
    out = env.from_string(text[start:end]).render(goat_zenoh_listen_port=7447, goat_zenoh_quic_port=7448,
                                                  goat_zenoh_quic_enabled=True, goat_zenoh_listen_loopback=True, **v)
    return [l.strip()[2:].strip('"') for l in out.splitlines() if l.strip().startswith("- ")]


class WithoutMeshIp(unittest.TestCase):
    def test_the_full_surface_and_every_name_at_the_lan_address(self):
        f = facts()
        gv = yaml.safe_load(render.vars_yml(f))
        self.assertEqual(gv["mesh_ip_a"], LAN)
        self.assertIs(gv["lan_front_door_full_surface"], True)
        self.assertEqual(gv["mesh_coredns_port"], 53)
        self.assertNotIn("goat_coredns_netbird_api", gv)
        self.assertEqual(set(records(render.zone_hosts(f)).values()), {LAN})


class WithMeshIp(unittest.TestCase):
    def setUp(self):
        self.f = facts(mesh_ip=MESH)
        self.gv = yaml.safe_load(render.vars_yml(self.f))

    def test_mesh_ip_a_is_the_mesh_address_and_the_switch_is_absent(self):
        self.assertEqual(self.gv["mesh_ip_a"], MESH)
        self.assertNotIn("lan_front_door_full_surface", self.gv)

    def test_the_peers_nameserver_is_mesh_coredns_reached_through_the_mesh(self):
        self.assertEqual(self.gv["mesh_coredns_port"], 5353)
        self.assertEqual(self.gv["goat_coredns_netbird_api"], "https://mgmt.{{ site_id }}.{{ site_dns_zone }}/api")
        z = records(render.zone_hosts(self.f))
        self.assertEqual(z[f"mgmt.{SITE}.{ZONE}"], MESH)

    def test_lan_zone_enrollment_names_at_the_lan_address_every_other_at_the_mesh_address(self):
        z = records(render.zone_hosts(self.f))
        for name, ip in z.items():
            with self.subTest(name=name):
                self.assertEqual(ip, LAN if name in ENROLLMENT else MESH)

    def test_mesh_zone_every_service_at_the_mesh_address_the_apex_at_the_lan_address(self):
        m = records(render.mesh_hosts(self.f))
        self.assertEqual(m.pop(f"netbird.{ZONE}"), LAN)
        self.assertEqual(set(m.values()), {MESH})
        for svc in ("auth", "oauth2", "dashboard", "mgmt", "admin.auth"):
            self.assertIn(f"{svc}.{SITE}.{ZONE}", m)

    def test_an_enrolled_peer_reaches_every_sign_in_name_through_a_router_that_admits_the_mesh(self):
        # Resolved through the mesh zone, the dashboard's sign-in names lead to the mesh
        # address, so the request arrives from the peer's mesh address; every router on
        # those names (the catch-alls included: discovery, JWKS, userinfo, sessions,
        # logout) admits it.
        m = records(render.mesh_hosts(self.f))
        http = routers(self.gv)
        peer = "100.70.0.9"
        for host in (f"dashboard.{SITE}.{ZONE}", f"auth.{SITE}.{ZONE}", f"oauth2.{SITE}.{ZONE}",
                     f"mgmt.{SITE}.{ZONE}"):
            self.assertEqual(m[host], MESH)
            named = {n: r for n, r in http["routers"].items() if f"Host(`{host}`)" in r["rule"]}
            self.assertTrue(named, host)
            for name, router in named.items():
                with self.subTest(router=name):
                    self.assertTrue(admits(http, router, peer))

    def test_the_router_names_the_mesh_address_and_mgmt_identity_both(self):
        s = sans(self.f)
        self.assertIn(f"TBD_{SITE.upper()}_MESH_IP_A", s["router"])
        self.assertNotIn(LAN, s["router"])
        self.assertIn(f"TBD_{SITE.upper()}_MESH_IP_A", s["mgmt-identity"])
        self.assertIn(LAN, s["mgmt-identity"])

    def test_the_router_compose_publishes_no_lan_listener(self):
        # ADR 1328 decision 4: with lite.mesh_ip the data router listens on its mesh
        # address alone. The render declares no goat_zenoh_listen_lan_host, so the role
        # default ("") holds, and the router compose's ports name the mesh address only.
        self.assertNotIn("goat_zenoh_listen_lan_host", self.gv)
        lan = self.gv.get("goat_zenoh_listen_lan_host",
                          yaml.safe_load((ROOT / "ops/ansible/roles/goat-zenoh/defaults/main.yml").read_text())
                          ["goat_zenoh_listen_lan_host"])
        ports = compose_ports(goat_zenoh_listen_host=MESH, goat_zenoh_listen_lan_host=lan)
        self.assertTrue(ports)
        self.assertFalse([p for p in ports if LAN in p], ports)
        self.assertTrue(all(p.startswith((MESH + ":", "127.0.0.1:")) for p in ports), ports)

    def test_without_mesh_ip_the_router_compose_keeps_the_lan_listener(self):
        gv = yaml.safe_load(render.vars_yml(facts()))
        ports = compose_ports(goat_zenoh_listen_host=LAN, goat_zenoh_listen_lan_host=gv["goat_zenoh_listen_lan_host"]
                              .replace("{{ goatlite_host }}", LAN))
        self.assertTrue(any(p.startswith(LAN + ":") for p in ports))

    def test_the_founder_context_dials_the_mesh_address(self):
        script = (ROOT / "ops/scripts/create-founder-identity.sh").read_text()
        self.assertIn('HOST="$LITE_MESH"', script)
        self.assertIn("yq -r '.lite.mesh_ip // \"\"' \"$REPO/goatlite.yaml\"", script)
        self.assertIn('if [ -n "$LITE_MESH" ]; then\n      kept="$(grep -v -e \'^portal_absent = \' -e \'^router_endpoint = \'', script)


class Refused(unittest.TestCase):
    def test_an_address_outside_netbirds_range(self):
        for bad in ("192.0.2.9", "100.128.0.1", "100.63.0.1", "not-an-address"):
            with self.subTest(mesh_ip=bad), self.assertRaises(render.Refuse):
                facts(mesh_ip=bad)

    def test_beside_lite_internet(self):
        with self.assertRaises(render.Refuse):
            facts(mesh_ip=MESH, internet={"zone": "zagros.example.org"})


class Drivers(unittest.TestCase):
    def test_both_standup_drivers_run_mesh_coredns_for_a_lan_goatlite_with_a_mesh_zone(self):
        step = "[lan] mesh CoreDNS from ops/dns/"
        sh = (ROOT / "ops/scripts/goat-standup.sh").read_text()
        rs = (ROOT / "crates/goatbuilder/src/standup.rs").read_text()
        self.assertIn('if [ "$PROFILE" != internet ] && [ "$JOINER" = 0 ] && [ -n "$LITE_MESH_IP" ]; then', sh)
        self.assertIn("goat-coredns.yml --limit $GROUP -e skip_zone_registry_check=true -e mesh_coredns_host_zone_route_enabled=false", sh)
        self.assertIn(step, sh)
        # The Rust condition and command are proved by the plan test
        # a_goatlite_with_lite_mesh_ip_plans_mesh_coredns in standup.rs.
        self.assertIn(step, rs)

    def test_goat_coredns_reads_the_declared_api(self):
        play = (ROOT / "ops/ansible/goat-coredns.yml").read_text()
        self.assertIn("netbird_api: \"{{ goat_coredns_netbird_api | default('https://' ~ site_dns_zone ~ '/api') }}\"", play)


if __name__ == "__main__":
    unittest.main()
