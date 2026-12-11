#!/usr/bin/env python3
"""The onboard runner's Kratos revoker login over postgres-a's Unix socket.

onboard_runner_db_socket (roles/onboard-runner, tasks/db-socket.yml): on, the
runner mounts postgres-a's postgres-a-run volume read-only at /run/postgresql,
runs as onboard_runner_uid, and GOAT_KRATOS_REVOKER_DSN names
host=/run/postgresql. The role refuses it, before anything is rendered, unless
postgres_a_socket_clients holds the runner's entry (kratos,
goat_identity_revoker, its uid), the revoker password is there, the Kratos
database is postgres-a, the uid is not 0 or 26, postgres-a keeps its socket in
the postgres-a-run volume, and postgres-a has loaded the entry's
scram-sha-256 line above its first local rule for every role. Off, the env
file and compose file are as before.

The checks run with ansible-playbook against a stand-in docker; the templates
render with the role's defaults.

Run: python3 -m pytest tests/test_onboard_runner_db_socket.py
"""
import json
import os
import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
ROLE = ROOT / "ops/ansible/roles/onboard-runner"
DEFAULTS = ROLE / "defaults/main.yml"
COMPOSE = ROLE / "templates/docker-compose.yml.j2"
ENV = ROLE / "templates/onboard-runner.env.j2"
TASKS = ROLE / "tasks/main.yml"
CHECKS = ROLE / "tasks/db-socket.yml"

ENTRY = {"name": "onboard-runner", "database": "kratos", "role": "goat_identity_revoker", "uid": 65532}
MOUNT = "volume mgmt-host_postgres-a-run"
RULES = "\n".join([
    "kratos goat_identity_revoker scram-sha-256",
    "all all peer",
    "all all peer",
])
SOCKET_DSN = "GOAT_KRATOS_REVOKER_DSN=host=/run/postgresql port=5432 dbname=kratos user=goat_identity_revoker password="

FAKE_DOCKER = textwrap.dedent("""\
    #!/usr/bin/env python3
    import json, os, sys
    a = sys.argv[1:]
    with open(os.environ["FAKE_DOCKER_LOG"], "a") as log:
        log.write(json.dumps(a) + "\\n")
    if a[:1] == ["inspect"]:
        print(os.environ.get("FAKE_MOUNT", ""))
    elif a[:1] == ["exec"] and "psql" in a:
        print(os.environ.get("FAKE_RULES", ""))
    """)

BASE = {
    "public_mgmt_fqdn": "netbird.zagros.example.org",
    "onboard_runner_image": "ghcr.io/example-org/onboard-runner@sha256:" + "0" * 64,
    "onboard_runner_portal_internal_url": "http://portal:8090",
    "onboard_runner_onboard_internal_url": "http://goat-id-console:8080",
    "onboard_runner_kratos_admin_url": "http://kratos:4434",
    "site_id": "zagros",
    "site_dns_zone": "zagros.example.org",
}


def ansible_or_skip(case):
    if shutil.which("ansible-playbook"):
        return
    if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
        case.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
    case.skipTest("ansible-playbook is required")


class Checks(unittest.TestCase):
    def setUp(self):
        ansible_or_skip(self)
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        (self.tmp / "bin").mkdir()
        tool = self.tmp / "bin" / "docker"
        tool.write_text(FAKE_DOCKER)
        tool.chmod(0o755)
        self.log = self.tmp / "docker.log"
        self.log.write_text("")
        self.out = self.tmp / "facts.json"

    def play(self, extra, ok=True, mount=MOUNT, rules=RULES):
        v = {"onboard_runner_db_socket": True, "onboard_runner_container_name": "onboard-runner",
             "onboard_runner_uid": 65532, "onboard_runner_kratos_postgres_host": "postgres-a",
             "onboard_runner_kratos_revoker_password": "0" * 32,
             "postgres_a_socket_clients": [ENTRY], **extra}
        play = self.tmp / "play.yml"
        play.write_text(textwrap.dedent(f"""\
            - hosts: localhost
              connection: local
              gather_facts: false
              vars: {json.dumps(v)}
              tasks:
                - ansible.builtin.include_tasks: {CHECKS}
                - ansible.builtin.copy:
                    dest: {self.out}
                    content: "{{{{ {{'volume': onboard_runner_db_socket_volume | default('')}} | to_json }}}}"
            """))
        env = dict(os.environ, PATH=f"{self.tmp / 'bin'}:{os.environ['PATH']}",
                   FAKE_DOCKER_LOG=str(self.log), FAKE_MOUNT=mount, FAKE_RULES=rules, ANSIBLE_NOCOLOR="1")
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", str(play)],
                           env=env, capture_output=True, text=True, timeout=180)
        if ok:
            self.assertEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-2000:])
        else:
            self.assertNotEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-2000:])
        return r.stdout

    def calls(self):
        return [json.loads(l) for l in self.log.read_text().splitlines() if l.strip()]

    def test_on_with_its_entry_and_its_line_loaded_names_postgres_a_volume(self):
        self.play({})
        self.assertEqual(json.loads(self.out.read_text())["volume"], "mgmt-host_postgres-a-run")

    def test_off_asks_postgres_a_nothing(self):
        self.play({"onboard_runner_db_socket": False})
        self.assertEqual(self.calls(), [])
        self.assertEqual(json.loads(self.out.read_text())["volume"], "")

    def test_a_switch_that_is_not_a_boolean_is_refused(self):
        out = self.play({"onboard_runner_db_socket": "yes"}, ok=False)
        self.assertIn("must be true or false", out)

    def test_refused_before_postgres_a_is_asked(self):
        cases = {
            "no entry": {"postgres_a_socket_clients": []},
            "an entry for another database": {"postgres_a_socket_clients": [dict(ENTRY, database="hydra")]},
            "an entry with another role": {"postgres_a_socket_clients": [dict(ENTRY, role="portal")]},
            "an entry with another uid": {"postgres_a_socket_clients": [dict(ENTRY, uid=1000)]},
            "an entry for another container": {"postgres_a_socket_clients": [dict(ENTRY, name="other")]},
            "uid 0": {"onboard_runner_uid": 0, "postgres_a_socket_clients": [dict(ENTRY, uid=0)]},
            "uid 26": {"onboard_runner_uid": 26, "postgres_a_socket_clients": [dict(ENTRY, uid=26)]},
            "no revoker password": {"onboard_runner_kratos_revoker_password": ""},
            "Kratos on another container": {"onboard_runner_kratos_postgres_host": "postgres-ory"},
        }
        for what, extra in cases.items():
            with self.subTest(what):
                self.log.write_text("")
                out = self.play(extra, ok=False)
                self.assertIn("Nothing was changed", out)
                self.assertEqual(self.calls(), [])

    def test_refused_by_what_postgres_a_has(self):
        cases = {
            "no socket mount": {"mount": ""},
            "a bind mount": {"mount": "bind "},
            "another volume": {"mount": "volume mgmt-host_spire-server-run"},
            "the line not loaded": {"rules": "all all peer"},
            "the line below a rule for all roles": {"rules": "all all peer\nkratos goat_identity_revoker scram-sha-256"},
            "an md5 line in its place": {"rules": "kratos goat_identity_revoker md5\nall all peer"},
        }
        for what, fake in cases.items():
            with self.subTest(what):
                out = self.play({}, ok=False, **fake)
                self.assertIn("Nothing was changed", out)


class Render(unittest.TestCase):
    def setUp(self):
        ansible_or_skip(self)

    def rendered(self, **extra):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            play = d / "play.yml"
            play.write_text(textwrap.dedent(f"""\
                - hosts: localhost
                  gather_facts: false
                  vars_files: [{DEFAULTS}]
                  tasks:
                    - ansible.builtin.template: {{src: {ENV}, dest: "{{{{ out }}}}/env"}}
                    - ansible.builtin.template: {{src: {COMPOSE}, dest: "{{{{ out }}}}/compose.yml"}}
                """))
            v = dict(BASE, out=str(d), onboard_runner_kratos_revoker_password="ab" * 16, **extra)
            r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-c", "local", str(play),
                                "-e", json.dumps(v)], capture_output=True, text=True, timeout=180)
            self.assertEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-2000:])
            return (d / "env").read_text(), yaml.safe_load((d / "compose.yml").read_text())

    def test_on_mounts_the_socket_read_only_runs_as_the_uid_and_names_the_socket(self):
        env, compose = self.rendered(onboard_runner_db_socket=True,
                                     onboard_runner_db_socket_volume="mgmt-host_postgres-a-run")
        svc = compose["services"]["onboard-runner"]
        self.assertIn("postgres-a-run:/run/postgresql:ro", svc["volumes"])
        self.assertEqual(svc["user"], "65532:65532")
        self.assertEqual(compose["volumes"]["postgres-a-run"],
                         {"external": True, "name": "mgmt-host_postgres-a-run"})
        dsn = [l for l in env.splitlines() if l.startswith("GOAT_KRATOS_REVOKER_DSN=")]
        self.assertEqual(len(dsn), 1)
        self.assertTrue(dsn[0].startswith(SOCKET_DSN), dsn[0])

    def test_off_is_the_tcp_login_and_no_mount(self):
        env, compose = self.rendered()
        svc = compose["services"]["onboard-runner"]
        self.assertNotIn("user", svc)
        self.assertFalse(any("/run/postgresql" in str(v) for v in svc.get("volumes", [])))
        self.assertNotIn("volumes", compose)
        dsn = [l for l in env.splitlines() if l.startswith("GOAT_KRATOS_REVOKER_DSN=")]
        self.assertEqual(len(dsn), 1)
        self.assertTrue(dsn[0].startswith("GOAT_KRATOS_REVOKER_DSN=host=postgres-a port=5432 "), dsn[0])


class Wiring(unittest.TestCase):
    def test_the_checks_run_before_the_env_file_and_the_compose_file_render(self):
        names = [t.get("name", "") for t in yaml.safe_load(TASKS.read_text())]
        checks = names.index("The Kratos revoker login over postgres-a's Unix socket")
        self.assertLess(names.index("Hand the runner the Kratos revoker login when this site has one"), checks)
        self.assertLess(checks, names.index("Render the compose env-file (mint credentials — 0600)"))
        self.assertLess(checks, names.index("Render the compose file"))

    def test_the_switch_defaults_off(self):
        self.assertIs(yaml.safe_load(DEFAULTS.read_text())["onboard_runner_db_socket"], False)


if __name__ == "__main__":
    unittest.main()
