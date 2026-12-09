#!/usr/bin/env python3
"""Mutual TLS on Kratos's and Hydra's public listeners: what the ory role renders.

Row 7 of docs/design/validated-encryption-every-hop.md, section 1.2. One switch,
ory_backend_mtls. On, Kratos's and Hydra's public listeners serve TLS with
their SVIDs and require a client certificate, selfservice-ui reaches Kratos
over the preload, and three spiffe-helpers keep the SVIDs current; the admin
listeners stay plain. Off, nothing of it is rendered.

Run: python3 ops/ansible/tests/ory-backend-mtls/test_ory_backend_mtls_render.py
"""
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import yaml

ANSIBLE = Path(__file__).resolve().parents[2]
REPO = ANSIBLE.parent.parent
ROLE = ANSIBLE / "roles/ory"
OVERLAY = ROLE / "templates/docker-compose.ory-mtls.yml.j2"
KRATOS = ROLE / "templates/ory/kratos.yaml.j2"
HYDRA = ROLE / "templates/ory/hydra.yaml.j2"
DEFAULTS = ROLE / "defaults/main.yml"
MAIN = ROLE / "tasks/main.yml"
HANDLERS = ROLE / "handlers/main.yml"
SPIRE_DEFAULTS = ANSIBLE / "roles/spire/defaults/main.yml"
WATCH = ANSIBLE / "roles/mgmt-host-compose-watch/files/mgmt-host-compose-watch.sh"
COMPOSE_DIR = REPO / "ops/compose/mgmt-host"

SITE_VARS = {
    "site_id": "zagros-b",
    "site_dns_zone": "zagros.example.org",
    "spire_trust_domain": "zagros-b.zagros.example.org",
    "ory_brand_name": "goat",
}
TD = "spiffe://zagros-b.zagros.example.org"
HAVE_ANSIBLE = shutil.which("ansible-playbook") is not None


def playbook(tasks, extra, tmp):
    play = Path(tmp) / "play.yml"
    play.write_text(yaml.safe_dump([{
        "hosts": "localhost", "gather_facts": False, "connection": "local",
        "vars_files": [str(DEFAULTS)], "vars": SITE_VARS, "tasks": tasks,
    }]))
    extra_vars = Path(tmp) / "extra.json"
    extra_vars.write_text(json.dumps(extra))
    env = dict(os.environ, ANSIBLE_NOCOLOR="1", ANSIBLE_LOCALHOST_WARNING="False",
               ANSIBLE_INVENTORY_UNPARSED_WARNING="False")
    # The switches go in as extra vars: the defaults file in vars_files would
    # outrank play vars.
    return subprocess.run(["ansible-playbook", "-i", "localhost,", "-e", "@%s" % extra_vars, str(play)],
                          capture_output=True, text=True, env=env, cwd=ANSIBLE)


def render(template, extra):
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "out"
        p = playbook([
            {"ansible.builtin.set_fact": {"_ory_trust_domain": SITE_VARS["spire_trust_domain"]}},
            {"ansible.builtin.copy": {
                "content": "{{ lookup('ansible.builtin.template', '%s') }}" % template,
                "dest": str(out), "mode": "0644"}},
        ], extra, tmp)
        if p.returncode != 0:
            raise AssertionError(p.stdout + p.stderr)
        return out.read_text()


@unittest.skipUnless(HAVE_ANSIBLE, "ansible-playbook is not on PATH")
class Overlay(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text = render(OVERLAY, {"ory_backend_mtls": True})
        cls.svc = yaml.safe_load(cls.text)["services"]

    def test_kratos_admits_the_ui_and_the_front_door(self):
        k = self.svc["kratos"]
        self.assertEqual(k["environment"]["GOAT_TLS_CLIENT_CA_FILE"], "/etc/goat-svid/bundle.pem")
        self.assertEqual(k["environment"]["GOAT_TLS_CLIENT_SPIFFE_IDS"], TD + "/selfservice-ui," + TD + "/traefik")
        self.assertEqual(k["volumes"], ["/var/lib/goat-ory-svid/kratos:/etc/goat-svid:ro"])

    def test_hydra_admits_management_and_the_front_door(self):
        h = self.svc["hydra"]
        self.assertEqual(h["environment"]["GOAT_TLS_CLIENT_SPIFFE_IDS"], TD + "/management-a," + TD + "/traefik")
        self.assertEqual(h["volumes"], ["/var/lib/goat-ory-svid/hydra:/etc/goat-svid:ro"])

    def test_the_ui_reaches_kratos_over_the_preload_and_admins_stay_plain(self):
        ui = self.svc["selfservice-ui"]
        env = ui["environment"]
        self.assertEqual(env["KRATOS_PUBLIC_URL"], "https://kratos:4433")
        self.assertEqual(env["NODE_OPTIONS"], "--require /goat/goat-upstream-mtls.js")
        self.assertEqual(env["GOAT_TLS_UPSTREAM_SPIFFE_IDS"], "kratos:4433=" + TD + "/kratos")
        for v in ("CERT_FILE", "KEY_FILE", "CA_FILE"):
            self.assertTrue(env["GOAT_TLS_UPSTREAM_" + v].startswith("/etc/goat-svid/"))
        # Admin URLs are the base file's (http); the overlay does not touch them.
        self.assertNotIn("KRATOS_ADMIN_URL", env)
        self.assertNotIn("HYDRA_ADMIN_URL", env)
        self.assertIn("./ory/goat-upstream-mtls.js:/goat/goat-upstream-mtls.js:ro", ui["volumes"])

    def test_each_helper_runs_as_its_workload_and_is_selected_by_its_service(self):
        users = {"kratos": "65532:65532", "hydra": "65532:65532", "selfservice-ui": "1000:1000"}
        self.assertEqual(self.svc["selfservice-ui"]["user"], "1000:1000")
        for svc, user in users.items():
            with self.subTest(svc=svc):
                h = self.svc[svc + "-spiffe-helper"]
                self.assertEqual(h["user"], user)
                self.assertEqual(h["network_mode"], "none")
                self.assertIn("/var/lib/goat-ory-svid/%s:/svid" % svc, h["volumes"])
                self.assertIn("/run/spire/sockets:/run/spire/sockets:ro", h["volumes"])
                self.assertRegex(h["image"], r"@sha256:[0-9a-f]{64}$")
                self.assertEqual(self.svc[svc]["depends_on"], {svc + "-spiffe-helper": {"condition": "service_started"}})

    @unittest.skipUnless(shutil.which("docker"), "docker is not on PATH")
    def test_compose_merges_the_overlay_over_the_ory_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            for f in ("docker-compose.yml", "docker-compose.ory.yml"):
                shutil.copy(COMPOSE_DIR / f, Path(tmp) / f)
            (Path(tmp) / "docker-compose.ory-mtls.yml").write_text(self.text)
            # Interpolated, with a stand-in for each variable the base files
            # require (${VAR:?...}): --no-interpolate leaves ${VAR:-default}
            # in volume specs, which older Compose releases cannot split.
            required = sorted(set(re.findall(r"\$\{([A-Z0-9_]+):?\?",
                                             "".join((COMPOSE_DIR / f).read_text() for f in
                                                     ("docker-compose.yml", "docker-compose.ory.yml")))))
            (Path(tmp) / "stand-in.env").write_text("".join("%s=stand-in\n" % v for v in required))
            env = {k: v for k, v in os.environ.items() if k in ("PATH", "HOME", "DOCKER_HOST", "DOCKER_CONFIG")}
            p = subprocess.run(["docker", "compose", "--env-file", "stand-in.env",
                                "-f", "docker-compose.yml", "-f", "docker-compose.ory.yml",
                                "-f", "docker-compose.ory-mtls.yml", "config", "--format", "json"],
                               capture_output=True, text=True, cwd=tmp, env=env)
            self.assertEqual(p.returncode, 0, p.stderr)
            merged = json.loads(p.stdout)["services"]

        def env(svc):
            e = merged[svc]["environment"]
            return e if isinstance(e, dict) else dict(x.split("=", 1) for x in e)
        k = merged["kratos"]
        self.assertIn("SECRETS_COOKIE", env("kratos"))  # the ory file's env is kept
        self.assertIn("GOAT_TLS_CLIENT_CA_FILE", env("kratos"))
        targets = [v["target"] for v in k["volumes"]]
        self.assertIn("/etc/config/kratos.yaml", targets)
        self.assertIn("/etc/goat-svid", targets)
        ui = env("selfservice-ui")
        self.assertEqual(ui["KRATOS_PUBLIC_URL"], "https://kratos:4433")
        # The admin URLs stay as the ory file sets them.
        base = yaml.safe_load((COMPOSE_DIR / "docker-compose.ory.yml").read_text())
        base_ui = base["services"]["selfservice-ui"]["environment"]
        for v in ("KRATOS_ADMIN_URL", "HYDRA_ADMIN_URL"):
            self.assertEqual(ui[v], base_ui[v])


ADMIN = {"ory_backend_mtls": True, "ory_admin_mtls": True,
         "ory_admin_mtls_loopback_image": "ghcr.io/example/hydra-admin-loopback:t@sha256:" + "0" * 64}
ADMIN_IDS = ",".join(TD + "/" + x for x in ("kratos", "selfservice-ui", "goat-id-console", "hydra-admin-loopback", "hydra"))


@unittest.skipUnless(HAVE_ANSIBLE, "ansible-playbook is not on PATH")
class AdminOverlay(unittest.TestCase):
    """ory_admin_mtls: Hydra's admin listener on mutual TLS, its callers with
    their SVIDs, the relay on the host's loopback in place of the publish."""

    @classmethod
    def setUpClass(cls):
        cls.text = render(OVERLAY, ADMIN)
        cls.svc = yaml.safe_load(cls.text)["services"]

    def test_hydra_admin_takes_its_own_list_and_public_keeps_its_own(self):
        e = self.svc["hydra"]["environment"]
        self.assertEqual(e["GOAT_TLS_CLIENT_SPIFFE_IDS_4445"], ADMIN_IDS)
        self.assertEqual(e["GOAT_TLS_CLIENT_SPIFFE_IDS"], TD + "/management-a," + TD + "/traefik")

    def test_hydra_healthcheck_presents_hydras_svid_to_its_dns_name(self):
        t = self.svc["hydra"]["healthcheck"]["test"][1]
        self.assertIn("https://hydra:4445/health/ready", t)
        for a in ("--certificate=/etc/goat-svid/svid.pem", "--private-key=/etc/goat-svid/svid-key.pem",
                  "--ca-certificate=/etc/goat-svid/bundle.pem", "-O /dev/null"):
            self.assertIn(a, t)
        self.assertNotIn("--spider", t)

    def test_kratos_and_the_ui_call_hydra_admin_with_their_svids(self):
        k = self.svc["kratos"]["environment"]
        self.assertEqual(k["GOAT_TLS_UPSTREAM_SPIFFE_IDS"], "hydra-admin:4445=" + TD + "/hydra")
        for v in ("CERT_FILE", "KEY_FILE", "CA_FILE"):
            self.assertTrue(k["GOAT_TLS_UPSTREAM_" + v].startswith("/etc/goat-svid/"))
        ui = self.svc["selfservice-ui"]["environment"]
        self.assertEqual(ui["HYDRA_ADMIN_URL"], "https://hydra-admin:4445")
        self.assertEqual(ui["GOAT_TLS_UPSTREAM_SPIFFE_IDS"], "kratos:4433=" + TD + "/kratos,hydra-admin:4445=" + TD + "/hydra")

    def test_the_relay_listens_on_the_hosts_loopback_and_dials_hydra_with_its_svid(self):
        r = self.svc["hydra-admin-loopback"]
        self.assertEqual(r["network_mode"], "host")
        self.assertEqual(r["image"], ADMIN["ory_admin_mtls_loopback_image"])
        self.assertEqual(r["user"], "65532:65532")
        self.assertEqual(r["cap_drop"], ["ALL"])
        self.assertIs(r["read_only"], True)
        self.assertNotIn("ports", r)
        e = r["environment"]
        self.assertEqual(e["GOAT_LOOPBACK_LISTEN"], "127.0.0.1:4445")
        self.assertEqual(e["GOAT_LOOPBACK_UPSTREAM"], "127.0.0.1:14445")
        self.assertEqual(e["GOAT_TLS_UPSTREAM_SPIFFE_IDS"], "127.0.0.1:14445=" + TD + "/hydra")
        self.assertEqual(r["volumes"], ["/var/lib/goat-ory-svid/hydra-admin-loopback:/etc/goat-svid:ro"])
        h = self.svc["hydra-admin-loopback-spiffe-helper"]
        self.assertEqual(h["user"], "65532:65532")
        self.assertEqual(h["network_mode"], "none")
        self.assertIn("/var/lib/goat-ory-svid/hydra-admin-loopback:/svid", h["volumes"])

    def test_off_renders_none_of_it(self):
        svc = yaml.safe_load(render(OVERLAY, {"ory_backend_mtls": True}))["services"]
        self.assertNotIn("hydra-admin-loopback", svc)
        self.assertNotIn("hydra-admin-loopback-spiffe-helper", svc)
        self.assertNotIn("GOAT_TLS_CLIENT_SPIFFE_IDS_4445", svc["hydra"]["environment"])
        self.assertNotIn("healthcheck", svc["hydra"])
        self.assertNotIn("GOAT_TLS_UPSTREAM_SPIFFE_IDS", svc["kratos"]["environment"])

    @unittest.skipUnless(shutil.which("docker"), "docker is not on PATH")
    def test_compose_moves_hydras_admin_publish_and_keeps_its_other_settings(self):
        with tempfile.TemporaryDirectory() as tmp:
            for f in ("docker-compose.yml", "docker-compose.ory.yml"):
                shutil.copy(COMPOSE_DIR / f, Path(tmp) / f)
            (Path(tmp) / "docker-compose.ory-mtls.yml").write_text(self.text)
            required = sorted(set(re.findall(r"\$\{([A-Z0-9_]+):?\?",
                                             "".join((COMPOSE_DIR / f).read_text() for f in
                                                     ("docker-compose.yml", "docker-compose.ory.yml")))))
            # HYDRA_ADMIN_HOST_PORT as tasks/backend-mtls.yml writes it to .env.
            (Path(tmp) / "stand-in.env").write_text("".join("%s=stand-in\n" % v for v in required)
                                                    + "HYDRA_ADMIN_HOST_PORT=14445\n")
            env = {k: v for k, v in os.environ.items() if k in ("PATH", "HOME", "DOCKER_HOST", "DOCKER_CONFIG")}
            p = subprocess.run(["docker", "compose", "--env-file", "stand-in.env",
                                "-f", "docker-compose.yml", "-f", "docker-compose.ory.yml",
                                "-f", "docker-compose.ory-mtls.yml", "config", "--format", "json"],
                               capture_output=True, text=True, cwd=tmp, env=env)
            self.assertEqual(p.returncode, 0, p.stderr)
            merged = json.loads(p.stdout)["services"]
        pub = {(x.get("host_ip"), str(x.get("published")), x["target"]) for x in merged["hydra"]["ports"]}
        self.assertIn(("127.0.0.1", "14445", 4445), pub)
        self.assertNotIn(("127.0.0.1", "4445", 4445), pub)
        self.assertIn("https://hydra:4445/health/ready", " ".join(merged["hydra"]["healthcheck"]["test"]))
        self.assertIn("interval", merged["hydra"]["healthcheck"])  # the ory file's timing is kept
        self.assertEqual(merged["hydra-admin-loopback"]["network_mode"], "host")


@unittest.skipUnless(HAVE_ANSIBLE, "ansible-playbook is not on PATH")
class Configs(unittest.TestCase):
    def serve(self, template, on):
        return yaml.safe_load(render(template, {"ory_backend_mtls": on}))["serve"]

    def test_on_gives_the_public_listeners_the_svid_and_leaves_admin_plain(self):
        k = self.serve(KRATOS, True)
        self.assertEqual(k["public"]["tls"], {"cert": {"path": "/etc/goat-svid/svid.pem"},
                                              "key": {"path": "/etc/goat-svid/svid-key.pem"}})
        self.assertNotIn("tls", k["admin"])
        h = self.serve(HYDRA, True)
        self.assertEqual(h["public"]["tls"], {"enabled": True, "cert": {"path": "/etc/goat-svid/svid.pem"},
                                              "key": {"path": "/etc/goat-svid/svid-key.pem"}})
        self.assertNotIn("tls", h["admin"])
        self.assertNotIn("tls", h)  # serve.tls unset: Hydra's admin listener has no TLS

    def test_admin_switch_gives_hydra_admin_the_svid_and_kratos_https(self):
        h = yaml.safe_load(render(HYDRA, ADMIN))["serve"]
        self.assertEqual(h["admin"]["tls"], {"enabled": True, "cert": {"path": "/etc/goat-svid/svid.pem"},
                                             "key": {"path": "/etc/goat-svid/svid-key.pem"}})
        self.assertNotIn("tls", h)
        self.assertEqual(yaml.safe_load(render(KRATOS, ADMIN))["oauth2_provider"]["url"], "https://hydra-admin:4445")
        self.assertEqual(yaml.safe_load(render(KRATOS, {"ory_backend_mtls": True}))["oauth2_provider"]["url"],
                         "http://hydra-admin:4445")

    def test_off_renders_no_tls(self):
        for t in (KRATOS, HYDRA):
            with self.subTest(template=t.name):
                s = self.serve(t, False)
                self.assertNotIn("tls", s["public"])
                self.assertNotIn("tls", s)


@unittest.skipUnless(HAVE_ANSIBLE, "ansible-playbook is not on PATH")
class Tasks(unittest.TestCase):
    def run_include(self, extra, tmp):
        return playbook([
            {"ansible.builtin.include_tasks": str(ROLE / "tasks/backend-mtls.yml")},
            {"ansible.builtin.debug": {"msg": "ARGS={{ _ory_compose_args }}"}},
        ], dict({"role_path": str(ROLE), "ory_compose_dir": tmp,
                 "ory_backend_mtls_svid_root": tmp + "/svid"}, **extra), tmp)

    def test_refuses_the_switch_without_the_front_doors(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = self.run_include({"ory_backend_mtls": True, "traefik_backend_mtls": False}, tmp)
            self.assertNotEqual(p.returncode, 0)
            self.assertIn("ory_backend_mtls is on and traefik_backend_mtls is off", p.stdout)
            self.assertEqual(sorted(os.listdir(tmp)), ["extra.json", "play.yml"])

    def test_off_removes_what_on_left_and_names_two_compose_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            os.makedirs(tmp + "/ory")
            os.makedirs(tmp + "/svid/kratos")
            for f in ("ory/spiffe-helper.conf", "ory/goat-upstream-mtls.js", "svid/kratos/svid-key.pem"):
                Path(tmp, f).write_text("x")
            p = self.run_include({"ory_backend_mtls": False}, tmp)
            self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
            self.assertIn('"ARGS=-f docker-compose.yml -f docker-compose.ory.yml"', p.stdout)
            self.assertEqual(os.listdir(tmp + "/ory"), [])
            self.assertFalse(os.path.exists(tmp + "/svid"))

    def test_refuses_the_admin_switch_without_its_prerequisites(self):
        cases = {
            "without ory_backend_mtls": {"ory_admin_mtls": True, "ory_backend_mtls": False,
                                         "ory_admin_mtls_loopback_image": ADMIN["ory_admin_mtls_loopback_image"]},
            "without the relay image": {"ory_admin_mtls": True, "ory_backend_mtls": True, "traefik_backend_mtls": True},
            "relay port taken by Hydra": dict(ADMIN, traefik_backend_mtls=True, ory_admin_mtls_hydra_port=4445),
        }
        for name, extra in cases.items():
            with self.subTest(case=name), tempfile.TemporaryDirectory() as tmp:
                p = self.run_include(extra, tmp)
                self.assertNotEqual(p.returncode, 0)
                self.assertIn("ory_admin_mtls needs ory_backend_mtls on", p.stdout)
                self.assertEqual(sorted(os.listdir(tmp)), ["extra.json", "play.yml"])

    def test_admin_off_removes_only_the_env_line_it_wrote(self):
        for line, kept in (("HYDRA_ADMIN_HOST_PORT=14445\n", False), ("HYDRA_ADMIN_HOST_PORT=24445\n", True)):
            with self.subTest(line=line.strip()), tempfile.TemporaryDirectory() as tmp:
                Path(tmp, ".env").write_text("OTHER=1\n" + line)
                os.makedirs(tmp + "/svid/hydra-admin-loopback")
                p = self.run_include({"ory_backend_mtls": False}, tmp)
                self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
                self.assertEqual(Path(tmp, ".env").read_text(), "OTHER=1\n" + (line if kept else ""))
                self.assertFalse(os.path.exists(tmp + "/svid"))

    def test_every_compose_command_names_the_compose_files_fact(self):
        for path in (MAIN, HANDLERS, ROLE / "tasks/backend-mtls-svids.yml"):
            with self.subTest(path=path.name):
                text = path.read_text()
                self.assertNotIn("-f docker-compose.yml -f docker-compose.ory.yml", text)
        self.assertEqual(MAIN.read_text().count("{{ _ory_compose_args }}"), 4)


class Declarations(unittest.TestCase):
    def test_the_switch_is_off_by_default(self):
        self.assertIs(yaml.safe_load(DEFAULTS.read_text())["ory_backend_mtls"], False)

    def test_the_admin_switch_is_off_by_default(self):
        d = yaml.safe_load(DEFAULTS.read_text())
        self.assertIs(d["ory_admin_mtls"], False)
        self.assertEqual(d["ory_admin_mtls_loopback_image"], "")

    def test_spire_issues_each_svid_to_its_helper(self):
        entries = yaml.safe_load(SPIRE_DEFAULTS.read_text())["spire_registration_entries"]
        for svc in ("kratos", "hydra", "selfservice-ui", "hydra-admin-loopback"):
            with self.subTest(svc=svc):
                e = [x for x in entries if x["spiffe_id"] == svc]
                self.assertEqual(len(e), 1)
                self.assertEqual(e[0]["selector"], "docker:label:com.docker.compose.service:%s-spiffe-helper" % svc)
                self.assertEqual(e[0]["cn_dns_name"], svc)

    def test_the_compose_watcher_layers_the_overlay_after_the_ory_file(self):
        text = WATCH.read_text()
        self.assertLess(text.index("docker-compose.ory.yml \\"), text.index("docker-compose.ory-mtls.yml \\"))
        self.assertLess(text.index("docker-compose.ory-mtls.yml \\"), text.index("docker-compose.obs.yml \\"))


FRONT_DOOR = ROLE / "tasks/backend-mtls-front-door.yml"

PLAIN_ROWS = """http:
  services:
    kratos-api:
      loadBalancer:
        servers:
          - url: "http://kratos:4433"
    hydra:
      loadBalancer:
        servers:
          - url: "http://hydra:4444"
"""
MTLS_ROWS = """http:
  services:
    kratos-api:
      loadBalancer:
        servers:
          - url: "https://kratos:4433"
        serversTransport: spiffe-kratos
    hydra:
      loadBalancer:
        servers:
          - url: "https://hydra:4444"
        serversTransport: spiffe-hydra
"""
OTHER_ROWS = """http:
  services:
    dashboard:
      loadBalancer:
        servers:
          - url: "http://dashboard:80"
"""


@unittest.skipUnless(HAVE_ANSIBLE, "ansible-playbook is not on PATH")
class FrontDoor(unittest.TestCase):
    """The switch is refused until a front door on the host dials Kratos and
    Hydra over mutual TLS, and while any still dials them in plain text."""

    def check(self, files, make_dir=True):
        with tempfile.TemporaryDirectory() as tmp:
            dyn = Path(tmp) / "dynamic"
            if make_dir:
                dyn.mkdir()
                for name, text in files.items():
                    (dyn / name).write_text(text)
            p = playbook([{"ansible.builtin.include_tasks": str(FRONT_DOOR)}],
                         {"ory_backend_mtls": True, "ory_backend_mtls_traefik_dynamic_dir": str(dyn)}, tmp)
            return p.returncode, p.stdout + p.stderr

    def test_the_rows_main_renders_today_are_refused(self):
        rc, out = self.check({"mgmt.yml": PLAIN_ROWS})
        self.assertNotEqual(rc, 0, out)
        self.assertIn("does not reach Kratos and Hydra over mutual TLS", out)
        self.assertRegex(out, r"spiffe-hydra transports: \S*mgmt\.yml")

    def test_mutual_tls_rows_pass(self):
        rc, out = self.check({"mgmt.yml": MTLS_ROWS, "other.yml": OTHER_ROWS})
        self.assertEqual(rc, 0, out)

    def test_a_plain_lan_front_door_beside_mutual_tls_rows_is_refused(self):
        rc, out = self.check({"mgmt.yml": MTLS_ROWS, "lan-mgmt-zagros.yml": PLAIN_ROWS.replace("kratos-api", "lan-kratos-api")})
        self.assertNotEqual(rc, 0, out)
        self.assertIn("lan-mgmt-zagros.yml", out)

    def test_mains_lan_front_door_beside_mutual_tls_rows_is_refused(self):
        lan = (ANSIBLE / "templates/lan-traefik/lan-mgmt-dynamic.yml.j2").read_text()
        rc, out = self.check({"mgmt.yml": MTLS_ROWS, "lan-mgmt-zagros.yml": lan})
        self.assertNotEqual(rc, 0, out)
        self.assertRegex(out, r"spiffe-hydra transports: \S*lan-mgmt-zagros\.yml\.")

    def test_a_lan_front_door_on_https_without_the_transports_is_refused(self):
        lan = MTLS_ROWS.replace("kratos-api", "lan-kratos-api").replace("    hydra:", "    lan-hydra:")
        lan = lan.replace("        serversTransport: spiffe-kratos\n", "").replace("        serversTransport: spiffe-hydra\n", "")
        rc, out = self.check({"mgmt.yml": MTLS_ROWS, "lan-mgmt-zagros.yml": lan})
        self.assertNotEqual(rc, 0, out)
        self.assertRegex(out, r"spiffe-hydra transports: \S*lan-mgmt-zagros\.yml\.")

    def test_https_without_the_spiffe_transports_is_refused(self):
        rc, out = self.check({"mgmt.yml": MTLS_ROWS.replace("        serversTransport: spiffe-hydra\n", "")})
        self.assertNotEqual(rc, 0, out)
        self.assertIn("Files routing to both with them: none", out)

    def test_no_front_door_is_refused(self):
        for files, make_dir in (({"other.yml": OTHER_ROWS}, True), ({}, True), ({}, False)):
            with self.subTest(files=sorted(files), make_dir=make_dir):
                rc, out = self.check(files, make_dir)
                self.assertNotEqual(rc, 0, out)
                self.assertIn("does not reach Kratos and Hydra over mutual TLS", out)

    def test_the_role_runs_it_only_with_the_switch_on(self):
        tasks = yaml.safe_load((ROLE / "tasks/backend-mtls.yml").read_text())
        inc = [t for t in tasks if t.get("ansible.builtin.include_tasks") == "backend-mtls-front-door.yml"]
        self.assertEqual(len(inc), 1)
        self.assertEqual(inc[0]["when"], "ory_backend_mtls | bool")


if __name__ == "__main__":
    unittest.main(verbosity=2)
