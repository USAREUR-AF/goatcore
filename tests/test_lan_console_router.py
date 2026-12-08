#!/usr/bin/env python3
"""A LAN site serves its identity console at admin.auth.<site>.<zone> on the
site's internal-CA leaf (GBI-41).

lan-traefik-routes.yml renders templates/lan-traefik/lan-mgmt-dynamic.yml.j2.
With id_admin_console_enabled it declares the console's router, on the file
certificate the play delivers: the mgmt-identity leaf, whose SAN list
goatlite-render.py writes into the site's certificate manifest. Traefik answers
a name no file certificate covers with its default certificate, so the leaf
names admin.auth.<site>.<zone>, and a leaf minted from that manifest by the
site's CA verifies for that name against the site's root.

Run: python3 -m pytest tests/test_lan_console_router.py
"""
import importlib.util
from pathlib import Path
import shutil
import subprocess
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

SITE, ZONE = "zagros", "zagros.lan"
CONSOLE = f"admin.auth.{SITE}.{ZONE}"


def mandatory(value, msg=None):
    if value is None or isinstance(value, jinja2.Undefined):
        raise AssertionError(msg or "mandatory value unset")
    return value


def rendered(**extra):
    env = jinja2.Environment(undefined=jinja2.StrictUndefined, keep_trailing_newline=True)
    env.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).lower() in ("1", "true", "yes", "on")
    env.filters["mandatory"] = mandatory
    env.filters["regex_replace"] = lambda v, pat, rep: __import__("re").sub(pat, rep, v)
    env.filters["urlsplit"] = lambda v, part: getattr(urlsplit(v), part)
    tvars = {"site_id": SITE, "site_dns_zone": ZONE, "tls_root": "/etc/goat/tls",
             "lan_allowlist_cidr": "192.0.2.0/24", "public_mgmt_fqdn": f"netbird.{ZONE}", **extra}
    return yaml.safe_load(env.from_string(TEMPLATE.read_text()).render(**tvars))


def lan_facts():
    key = tempfile.NamedTemporaryFile("w", suffix=".pub", delete=False)
    key.write("placeholder: load_config only checks that the file exists\n")
    key.close()
    doc = {"schema": "goatbuilder/v1", "preset": "lite",
           "lite": {"name": SITE, "host": "192.0.2.50", "ssh_user": "ubuntu",
                    "admin": "admin@example.org", "ssh_pubkey": key.name}}
    cfg = tempfile.NamedTemporaryFile("w", suffix=".yaml", delete=False)
    yaml.safe_dump(doc, cfg)
    cfg.close()
    return render.facts(render.load_config(Path(cfg.name), SITE))


def mgmt_identity_sans():
    f = lan_facts()
    leaves = yaml.safe_load(render.manifest_yaml(f))
    leaf = next(x for x in leaves["leaves"] if x["name"] == "mgmt-identity")
    return f["zone"], [s for s in leaf["sans"] if not s.startswith("TBD_")]


class ConsoleRouter(unittest.TestCase):
    def test_the_console_router_is_declared_on_the_file_certificate(self):
        doc = rendered(id_admin_console_enabled=True)
        router = doc["http"]["routers"]["lan-id-admin-console"]
        self.assertEqual(router["rule"], f"Host(`{CONSOLE}`)")
        self.assertEqual(router["entryPoints"], ["websecure"])
        self.assertEqual(router["tls"], {}, "the router takes the file certificate, not a resolver")
        self.assertIn("lan-mesh-allowlist", router["middlewares"])
        servers = doc["http"]["services"][router["service"]]["loadBalancer"]["servers"]
        self.assertEqual(servers, [{"url": "http://oauth2-proxy-id-console:4180"}], "behind the admin fence")
        certs = doc["tls"]["certificates"]
        self.assertEqual(certs, [{"certFile": "/etc/goat/tls/mgmt-identity/cert.pem",
                                  "keyFile": "/etc/goat/tls/mgmt-identity/key.pem"}])

    def test_no_console_router_where_the_console_is_not_enabled(self):
        for extra in ({}, {"id_admin_console_enabled": False}):
            doc = rendered(**extra)
            self.assertNotIn("lan-id-admin-console", doc["http"]["routers"], extra)
            self.assertNotIn("lan-id-admin-console", doc["http"]["services"], extra)


class ConsoleCertificate(unittest.TestCase):
    def test_the_leaf_manifest_names_the_console(self):
        zone, sans = mgmt_identity_sans()
        self.assertIn(f"admin.auth.{SITE}.{zone}", sans)

    def test_the_lan_zone_names_the_console(self):
        names = [n for line in render.zone_hosts(lan_facts()).splitlines()
                 if line and not line.startswith("#") for n in line.split()[1:]]
        self.assertIn(f"admin.auth.{SITE}.{ZONE}", names)

    @unittest.skipUnless(shutil.which("openssl"), "openssl not installed")
    def test_a_leaf_minted_from_the_manifest_verifies_for_the_console_against_the_site_root(self):
        zone, sans = mgmt_identity_sans()
        console = f"admin.auth.{SITE}.{zone}"
        with tempfile.TemporaryDirectory() as d:
            p = Path(d)

            def ossl(*args):
                r = subprocess.run(["openssl", *args], cwd=d, capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, r.stderr)
                return r.stdout

            ossl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                 "-keyout", "root.key", "-out", "root.pem", "-days", "2", "-subj", f"/CN={SITE} root",
                 "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign")
            ossl("req", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                 "-keyout", "leaf.key", "-out", "leaf.csr", "-subj", f"/CN=netbird.{zone}")
            (p / "ext.cnf").write_text("subjectAltName=" + ",".join(f"DNS:{s}" for s in sans)
                                       + "\nextendedKeyUsage=serverAuth\n")
            ossl("x509", "-req", "-in", "leaf.csr", "-CA", "root.pem", "-CAkey", "root.key",
                 "-CAcreateserial", "-out", "leaf.pem", "-days", "1", "-extfile", "ext.cnf")
            out = ossl("verify", "-CAfile", "root.pem", "-verify_hostname", console, "leaf.pem")
            self.assertIn("leaf.pem: OK", out)
            # A name the leaf does not carry fails the same check: the check reads the SANs.
            r = subprocess.run(["openssl", "verify", "-CAfile", "root.pem", "-verify_hostname",
                                f"nothere.{SITE}.{zone}", "leaf.pem"], cwd=d, capture_output=True, text=True)
            self.assertNotEqual(r.returncode, 0, r.stdout)


if __name__ == "__main__":
    unittest.main()
