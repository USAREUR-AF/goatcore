#!/usr/bin/env python3
"""goat-id-console calls Hydra's admin listener with its SVID under ory_admin_mtls.

Row 7 of docs/design/validated-encryption-every-hop.md. With ory_admin_mtls on
(roles/ory), Hydra's admin listener serves TLS and admits goat-id-console's
SPIFFE ID; roles/id-admin-console then points the tenant IdP's Hydra admin URL
at https://hydra-admin:4445, sets IDP_TENANT_HYDRA_ADMIN_SPIFFE_ID to Hydra's ID and
runs the console's spiffe-helper. Off, the console calls http://hydra-admin:4445 as
before and runs no helper for it.

Run: python3 ops/ansible/tests/ory-backend-mtls/test_console_hydra_admin_render.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import yaml

ANSIBLE = Path(__file__).resolve().parents[2]
ROLE = ANSIBLE / "roles/id-admin-console"
DEFAULTS = ROLE / "defaults/main.yml"
STORE_DEFAULTS = ANSIBLE / "roles/id-admin-console-store/defaults/main.yml"
ENV = ROLE / "templates/id-admin-console.env.j2"
COMPOSE = ROLE / "templates/docker-compose.id-admin-console.yml.j2"
TASKS = ROLE / "tasks/main.yml"
ORY_OVERLAY = ANSIBLE / "roles/ory/templates/docker-compose.ory-mtls.yml.j2"
SPIRE_DEFAULTS = ANSIBLE / "roles/spire/defaults/main.yml"

SITE_VARS = {
    "site_id": "zagros-b",
    "site_dns_zone": "zagros.example.org",
    "spire_trust_domain": "zagros-b.zagros.example.org",
    "fabric_health_spiffe_helper_image": "ghcr.io/spiffe/spiffe-helper:0.10.1",
    "id_admin_console_image": "ghcr.io/zagros/goat-id-console@sha256:" + "0" * 64,
}
TD = "spiffe://zagros-b.zagros.example.org"
HAVE_ANSIBLE = shutil.which("ansible-playbook") is not None


def playbook(tasks, extra, tmp):
    play = Path(tmp) / "play.yml"
    play.write_text(yaml.safe_dump([{
        "hosts": "localhost", "gather_facts": False, "connection": "local",
        "vars_files": [str(STORE_DEFAULTS), str(DEFAULTS)], "vars": SITE_VARS, "tasks": tasks,
    }]))
    extra_vars = Path(tmp) / "extra.json"
    extra_vars.write_text(json.dumps(extra))
    env = dict(os.environ, ANSIBLE_NOCOLOR="1", ANSIBLE_LOCALHOST_WARNING="False",
               ANSIBLE_INVENTORY_UNPARSED_WARNING="False")
    return subprocess.run(["ansible-playbook", "-i", "localhost,", "-e", "@%s" % extra_vars, str(play)],
                          capture_output=True, text=True, env=env, cwd=ANSIBLE)


def render(template, extra):
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "out"
        p = playbook([{"ansible.builtin.copy": {
            "content": "{{ lookup('ansible.builtin.template', '%s') }}" % template,
            "dest": str(out), "mode": "0644"}}], extra, tmp)
        if p.returncode != 0:
            raise AssertionError(p.stdout + p.stderr)
        return out.read_text()


def env_lines(text):
    return dict(l.split("=", 1) for l in text.splitlines() if l and not l.startswith("#") and "=" in l
                and not l.startswith("{"))


def https_assert():
    for t in yaml.safe_load(TASKS.read_text()):
        if t.get("name") == "Require https for each IdP admin URL whose SPIFFE ID is set":
            return t
    raise AssertionError("the https assert is gone from %s" % TASKS)


@unittest.skipUnless(HAVE_ANSIBLE, "ansible-playbook is not on PATH")
class Env(unittest.TestCase):
    def test_on_calls_hydra_admin_over_https_with_hydras_id(self):
        env = env_lines(render(ENV, {"ory_admin_mtls": True}))
        self.assertEqual(env["IDP_TENANT_HYDRA_ADMIN_URL"], "https://hydra-admin:4445")
        self.assertEqual(env["IDP_TENANT_HYDRA_ADMIN_SPIFFE_ID"], TD + "/hydra")
        self.assertNotIn("IDP_TENANT_KRATOS_ADMIN_SPIFFE_ID", env)

    def test_off_keeps_plain_http_to_the_hydra_service(self):
        env = env_lines(render(ENV, {}))
        self.assertEqual(env["IDP_TENANT_HYDRA_ADMIN_URL"], "http://hydra-admin:4445")
        self.assertFalse([k for k in env if k.endswith("_ADMIN_SPIFFE_ID")])

    def test_operator_idp_takes_its_own_ids(self):
        env = env_lines(render(ENV, {
            "id_admin_console_idp_operator_kratos_admin_url": "https://kratos-op:4434",
            "id_admin_console_idp_operator_hydra_admin_url": "https://hydra-op:4445",
            "id_admin_console_idp_operator_hydra_admin_spiffe_id": TD + "/hydra-op"}))
        self.assertEqual(env["IDP_OPERATOR_HYDRA_ADMIN_SPIFFE_ID"], TD + "/hydra-op")
        self.assertNotIn("IDP_OPERATOR_KRATOS_ADMIN_SPIFFE_ID", env)


@unittest.skipUnless(HAVE_ANSIBLE, "ansible-playbook is not on PATH")
class Compose(unittest.TestCase):
    def test_on_runs_the_consoles_helper_and_mounts_its_svid(self):
        svc = yaml.safe_load(render(COMPOSE, {"ory_admin_mtls": True}))["services"]
        self.assertIn("goat-id-console-spiffe-helper", svc)
        self.assertIn("/var/lib/goat-id-console-svid:/svid:ro", svc["goat-id-console"]["volumes"])

    def test_off_runs_no_helper(self):
        svc = yaml.safe_load(render(COMPOSE, {}))["services"]
        self.assertNotIn("goat-id-console-spiffe-helper", svc)


class Identity(unittest.TestCase):
    def test_hydra_admits_the_id_the_consoles_spire_entry_gives(self):
        entries = [e["spiffe_id"] for e in yaml.safe_load(SPIRE_DEFAULTS.read_text())["spire_registration_entries"]]
        self.assertIn("goat-id-console", entries)
        self.assertIn("{{ td }}/goat-id-console", ORY_OVERLAY.read_text().split("GOAT_TLS_CLIENT_SPIFFE_IDS_4445:")[1].splitlines()[0])


@unittest.skipUnless(HAVE_ANSIBLE, "ansible-playbook is not on PATH")
class Refusal(unittest.TestCase):
    def run_assert(self, extra):
        with tempfile.TemporaryDirectory() as tmp:
            return playbook([https_assert()], extra, tmp)

    def test_an_id_with_an_http_url_is_refused(self):
        p = self.run_assert({"id_admin_console_idp_tenant_hydra_admin_spiffe_id": TD + "/hydra"})
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("id_admin_console_idp_tenant_hydra_admin_spiffe_id is %s/hydra" % TD, p.stdout)

    def test_on_and_off_pass(self):
        for extra in ({}, {"ory_admin_mtls": True}):
            with self.subTest(extra=extra):
                p = self.run_assert(extra)
                self.assertEqual(p.returncode, 0, p.stdout + p.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
