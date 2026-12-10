#!/usr/bin/env python3
"""The internet front door serves enrollment only (acme_front_door_enrollment_only).

traefik-acme.yml renders templates/traefik-acme/mgmt-dynamic.yml.j2. Off the
mesh, a request reaches Traefik's `enrollment` entrypoint (the relay tunnel's
target). With acme_front_door_enrollment_only, the routers there that serve
anything must equal ENROLLMENT: NetBird's management and signal gRPC services,
and the token-gated ingests for hosts outside the mesh (relays, signal
federation) where their switches are on. Management's REST API is then
reached through the mesh only. Without the switch the apex router takes every
path, as before.

Run: python3 -m pytest tests/test_acme_front_door_enrollment_only.py
"""
from itertools import product
from pathlib import Path
import re
import unittest
from urllib.parse import urlsplit

import jinja2
import yaml

ROOT = Path(__file__).resolve().parents[1]
TEMPLATE = ROOT / "ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2"

SITE, APEX, FED = "zagros", "netbird.zagros.example.org", "signal-fed.zagros.example.org"

ENROLLMENT = {
    ("mgmt-public", f"Host(`{APEX}`) && PathPrefix(`/management.ManagementService/`)"),
    ("signal", f"Host(`{APEX}`) && PathPrefix(`/signalexchange.SignalExchange/`)"),
}
RELAY_INGEST = ("relay-metrics-ingest", f"Host(`{APEX}`) && PathPrefix(`/relay-metrics-ingest`)")
FEDERATION = ("signal-federation", f"Host(`{FED}`) && PathPrefix(`/signalfederation.SignalFederation/`)")

OPTIONAL = ("relay_health_enabled", "signal_federation_ingress_enabled", "netbird_dashboard_read_only",
            "id_admin_console_enabled")


def lookup(kind, *args, **kwargs):
    """Ansible's lookups as this template uses them, with no external services."""
    if kind == "varnames":
        return []
    if kind == "vars":
        return kwargs.get("default")
    raise KeyError(kind)


def rendered(**extra):
    env = jinja2.Environment(undefined=jinja2.StrictUndefined)
    env.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).lower() in ("1", "true", "yes", "on")
    env.filters["regex_replace"] = lambda v, pat, rep: re.sub(pat, rep, v)
    env.filters["regex_escape"] = re.escape
    env.filters["urlsplit"] = lambda v, part: getattr(urlsplit(v), part)
    env.filters["items2dict"] = lambda rows, key_name="key", value_name="value": {
        r[key_name]: r[value_name] for r in rows}
    env.tests["search"] = lambda v, pat: re.search(pat, v) is not None
    env.tests["regex"] = lambda v, pat: re.match(pat, v) is not None
    tvars = {"site_id": SITE, "public_mgmt_fqdn": APEX, "site_dns_zone": APEX,
             "signal_federation_ingress_fqdn": FED, "lookup": lookup, **extra}
    return yaml.safe_load(env.from_string(TEMPLATE.read_text()).render(**tvars))["http"]["routers"]


def off_mesh(routers):
    """(name, rule) of every router on the enrollment entrypoint that serves something."""
    return {(name, " ".join(r["rule"].split())) for name, r in routers.items()
            if "enrollment" in r.get("entryPoints", []) and r.get("service") != "noop@internal"}


def combinations():
    for values in product((False, True), repeat=len(OPTIONAL)):
        yield dict(zip(OPTIONAL, values))


class EnrollmentOnly(unittest.TestCase):
    def test_off_the_mesh_only_enrollment_and_the_outside_ingests_are_served(self):
        for extra in combinations():
            with self.subTest(**extra):
                want = set(ENROLLMENT)
                if extra["relay_health_enabled"]:
                    want.add(RELAY_INGEST)
                if extra["signal_federation_ingress_enabled"]:
                    want.add(FEDERATION)
                self.assertEqual(off_mesh(rendered(acme_front_door_enrollment_only=True, **extra)), want)

    def test_without_the_switch_the_apex_takes_every_path(self):
        for extra in ({}, {"acme_front_door_enrollment_only": False}):
            routers = rendered(**extra)
            self.assertEqual(routers["mgmt-public"]["rule"], f"Host(`{APEX}`)")

    def test_the_mesh_keeps_the_whole_apex(self):
        # The REST API leaves the internet, not the mesh: the websecure twin
        # still takes every path on the apex behind the mesh allowlist.
        routers = rendered(acme_front_door_enrollment_only=True)
        twin = routers["mgmt-mesh-apex"]
        self.assertEqual(twin["rule"], f"Host(`{APEX}`)")
        self.assertEqual(twin["entryPoints"], ["websecure"])
        self.assertIn("mesh-source-allowlist", twin["middlewares"])
        self.assertEqual(twin["service"], routers["mgmt-public"]["service"])


if __name__ == "__main__":
    unittest.main()
