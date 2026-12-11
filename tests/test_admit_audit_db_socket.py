"""admit-audit on postgres-a's Unix socket (ADR 1323 decision 2).

With admit_audit_db_socket, admit-audit mounts postgres-a's socket directory
(the postgres-a-run volume) read only at /run/postgresql, runs as uid 65532,
and its DSN gains host=/run/postgresql, which pgx takes in place of the URL's
host; Postgres authenticates it by the `local netbird admit_audit
scram-sha-256` line that tasks/postgres-a-hba.yml renders from the
deployment's postgres_a_socket_clients.

Checked:
  - the overlay: admit-audit runs as 65532, mounts the volume .env names (an
    empty volume of its own when unset) read only at /run/postgresql, and its
    DSN ends with the socket parameter; `docker compose config` off keeps the
    DSN's host and admit-audit's own volume, on gives host=/run/postgresql and
    postgres-a-run;
  - deploy.yml refuses, before any change: a non-boolean switch, the socket
    and TLS switches together, and with the switch on a postgres_a_socket_clients
    without exactly one admit-audit entry whose database, role and uid match
    the role's, or a postgres-a whose socket is not in postgres-a-run;
  - .env carries the socket parameter and volume only when on;
  - the writer's default run comes after .env and before admit-audit starts,
    only when on.

Run: python3 -m pytest tests/test_admit_audit_db_socket.py
"""
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile
import textwrap
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
ROLE = ROOT / "ops/ansible/roles/admit-audit"
OVERLAY = ROOT / "ops/compose/mgmt-host/docker-compose.admit-audit.yml"
ENTRY = {"name": "admit-audit", "database": "netbird", "role": "admit_audit", "uid": 65532}
ROLE_VARS = {"pg_admit_audit_db": "netbird", "pg_admit_audit_role": "admit_audit", "admit_audit_uid": 65532}

# Stand-in docker: answers `docker inspect` with FAKE_MOUNT and records argv.
FAKE_DOCKER = textwrap.dedent("""\
    #!/usr/bin/env python3
    import json, os, sys
    with open(os.environ["FAKE_DOCKER_LOG"], "a") as log:
        log.write(json.dumps(sys.argv[1:]) + "\\n")
    if sys.argv[1:2] == ["inspect"]:
        print(os.environ.get("FAKE_MOUNT", ""))
    """)


def deploy_tasks():
    return yaml.safe_load((ROLE / "tasks/deploy.yml").read_text())


def task_named(name):
    return next(t for t in deploy_tasks() if t.get("name") == name)


def names():
    return [t.get("name", "") for t in deploy_tasks()]


class PlayCase(unittest.TestCase):
    def setUp(self):
        if not shutil.which("ansible-playbook"):
            if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
                self.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
            self.skipTest("ansible-playbook is required")
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        (self.tmp / "bin").mkdir()
        tool = self.tmp / "bin" / "docker"
        tool.write_text(FAKE_DOCKER)
        tool.chmod(0o755)
        self.log = self.tmp / "docker.log"
        self.log.write_text("")

    def play(self, vars_, tasks, ok=True, mount="volume mgmt-host_postgres-a-run"):
        (self.tmp / "play.yml").write_text(textwrap.dedent(f"""\
            - hosts: localhost
              connection: local
              gather_facts: false
              vars: {json.dumps(vars_)}
              tasks:
            """) + textwrap.indent(tasks, "    "))
        env = dict(os.environ, PATH=f"{self.tmp / 'bin'}:{os.environ['PATH']}",
                   FAKE_DOCKER_LOG=str(self.log), FAKE_MOUNT=mount, ANSIBLE_NOCOLOR="1")
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", str(self.tmp / "play.yml")],
                           env=env, capture_output=True, text=True)
        if ok:
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        else:
            self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        return r.stdout


class Overlay(unittest.TestCase):
    def setUp(self):
        self.cfg = yaml.safe_load(OVERLAY.read_text())
        self.a = self.cfg["services"]["admit-audit"]

    def test_runs_as_a_fixed_uid_that_is_not_root_or_postgres(self):
        self.assertEqual(self.a["user"], "65532:65532")
        defaults = yaml.safe_load((ROLE / "defaults/main.yml").read_text())
        self.assertEqual(defaults["admit_audit_uid"], 65532)
        self.assertIs(defaults["admit_audit_db_socket"], False)

    def test_mounts_the_socket_volume_read_only_and_names_it_from_env(self):
        self.assertIn("${ADMIT_AUDIT_DB_SOCKET_VOLUME:-admit-audit-run}:/run/postgresql:ro", self.a["volumes"])
        self.assertIn("admit-audit-run", self.cfg["volumes"])
        self.assertTrue(self.a["environment"]["ADMIT_AUDIT_DSN"].endswith("${ADMIT_AUDIT_DB_SOCKET_PARAM:-}"))

    def test_compose_config_off_and_on(self):
        if not shutil.which("docker") or subprocess.run(["docker", "compose", "version"],
                                                        capture_output=True).returncode != 0:
            self.skipTest("docker compose is required")
        env = {"PATH": os.environ["PATH"], "HOME": os.environ.get("HOME", "/tmp"),
               "ADMIT_AUDIT_PASSWORD": "p" * 16, "SITE_NAME": "zagros-a",
               "ADMIT_AUDIT_IMAGE": "registry.example/x@sha256:" + "a" * 64}
        self.assertLessEqual(set(re.findall(r"\$\{([A-Z0-9_]+):\?", OVERLAY.read_text())), set(env))
        with tempfile.TemporaryDirectory() as d:
            base = Path(d) / "base.yml"
            base.write_text(yaml.safe_dump({
                "networks": {"mgmt": {}},
                "volumes": {"postgres-a-run": {}},
                "services": {"postgres-a": {"image": "registry.example/pg@sha256:" + "b" * 64,
                                            "healthcheck": {"test": ["CMD", "true"]},
                                            "volumes": ["postgres-a-run:/run/postgresql"]}}}))

            def config(extra):
                r = subprocess.run(["docker", "compose", "--project-directory", d, "-p", "mgmt-host",
                                    "-f", str(base), "-f", str(OVERLAY),
                                    "config", "--format", "json", "--no-path-resolution"],
                                   env=dict(env, **extra), capture_output=True, text=True)
                self.assertEqual(r.returncode, 0, r.stderr)
                return json.loads(r.stdout)["services"]["admit-audit"]

            def socket_mount(svc):
                return next(v for v in svc["volumes"] if v["target"] == "/run/postgresql")

            off = config({})
            self.assertTrue(off["environment"]["ADMIT_AUDIT_DSN"].endswith("@postgres-a:5432/netbird?sslmode=disable"))
            self.assertEqual(socket_mount(off)["source"], "admit-audit-run")
            self.assertTrue(socket_mount(off)["read_only"])
            on = config({"ADMIT_AUDIT_DB_SOCKET_PARAM": "&host=/run/postgresql",
                         "ADMIT_AUDIT_DB_SOCKET_VOLUME": "postgres-a-run"})
            self.assertTrue(on["environment"]["ADMIT_AUDIT_DSN"].endswith("/netbird?sslmode=disable&host=/run/postgresql"))
            self.assertEqual(socket_mount(on)["source"], "postgres-a-run")
            self.assertTrue(socket_mount(on)["read_only"])
            self.assertEqual(on["user"], "65532:65532")


class Refusals(PlayCase):
    CHECKS = ["Require admit_audit_db_socket to be a boolean",
              "Refuse admit_audit_db_tls and admit_audit_db_socket together",
              "Require admit-audit's entry in postgres_a_socket_clients when admit_audit_db_socket",
              "postgres-a's socket directory (admit_audit_db_socket)",
              "Require postgres-a to keep its socket in the postgres-a-run volume"]

    def tasks(self):
        return yaml.safe_dump([task_named(n) for n in self.CHECKS])

    def run_checks(self, ok=True, mount="volume mgmt-host_postgres-a-run", **vars_):
        v = dict(ROLE_VARS, admit_audit_db_tls=False, admit_audit_db_socket=True,
                 postgres_a_socket_clients=[ENTRY])
        v.update(vars_)
        return self.play(v, self.tasks(), ok=ok, mount=mount)

    def test_the_checks_come_before_any_change(self):
        n = names()
        first_change = n.index("Create the admit_audit PG role, set its password and grant (primary only)")
        for check in self.CHECKS:
            self.assertLess(n.index(check), first_change, check)

    def test_on_with_its_entry_passes(self):
        self.run_checks()
        self.run_checks(postgres_a_socket_clients=[dict(ENTRY, uid="65532"),
                                                   {"name": "other", "database": "portal", "role": "portal", "uid": 1001}])

    def test_off_needs_no_entry_and_reads_nothing(self):
        self.run_checks(admit_audit_db_socket=False, postgres_a_socket_clients=[])
        self.assertEqual(self.log.read_text(), "")

    def test_a_non_boolean_switch_is_refused(self):
        for value in ("true", "false", "yes", 1):
            self.run_checks(ok=False, admit_audit_db_socket=value)

    def test_tls_and_socket_together_are_refused(self):
        out = self.run_checks(ok=False, admit_audit_db_tls=True)
        self.assertIn("both true", out)

    def test_a_missing_or_mismatched_entry_is_refused(self):
        cases = {
            "no list": [],
            "no entry for admit-audit": [{"name": "other", "database": "netbird", "role": "admit_audit", "uid": 65532}],
            "another database": [dict(ENTRY, database="kratos")],
            "another role": [dict(ENTRY, role="monitoring")],
            "another uid": [dict(ENTRY, uid=1000)],
            "two entries": [ENTRY, dict(ENTRY, database="kratos")],
        }
        for what, clients in cases.items():
            with self.subTest(what):
                out = self.run_checks(ok=False, postgres_a_socket_clients=clients)
                self.assertIn("name: admit-audit, database: netbird, role: admit_audit", out)
                self.assertIn("Nothing was changed", out)

    def test_a_postgres_a_without_the_socket_volume_is_refused(self):
        for mount in ("", "bind ", "volume mgmt-host_other"):
            with self.subTest(mount):
                out = self.run_checks(ok=False, mount=mount)
                self.assertIn("postgres-a-run volume", out)


class Env(PlayCase):
    def test_env_carries_the_socket_parameter_and_volume_only_when_on(self):
        block = task_named("Append admit-audit env vars to /opt/mgmt-host/.env")["ansible.builtin.blockinfile"]["block"]
        src = self.tmp / "env.j2"
        src.write_text(block)
        rendered = {}
        for on in (True, False):
            dest = self.tmp / f"env-{on}"
            self.play({"admit_audit_db_tls": False, "admit_audit_db_socket": on, "admit_audit_password": "pw",
                       "admit_audit_image": "img"},
                      f"- ansible.builtin.template:\n    src: {src}\n    dest: {dest}\n")
            rendered[on] = dest.read_text()
        self.assertEqual(rendered[False], "ADMIT_AUDIT_PASSWORD=pw\nADMIT_AUDIT_IMAGE=img\n")
        self.assertEqual(rendered[True], rendered[False] + "ADMIT_AUDIT_DB_SOCKET_PARAM=&host=/run/postgresql\n"
                         "ADMIT_AUDIT_DB_SOCKET_VOLUME=postgres-a-run\n")


class Unset(PlayCase):
    def test_deploy_reads_the_switch_as_off_when_a_play_does_not_set_it(self):
        # deploy.yml included without the role's defaults, as other tests do.
        checks = yaml.safe_dump([task_named(n) for n in Refusals.CHECKS])
        self.play(dict(ROLE_VARS, admit_audit_db_tls=False), checks)
        self.assertEqual(self.log.read_text(), "")
        block = task_named("Append admit-audit env vars to /opt/mgmt-host/.env")["ansible.builtin.blockinfile"]["block"]
        src = self.tmp / "env.j2"
        src.write_text(block)
        dest = self.tmp / "env"
        self.play({"admit_audit_db_tls": False, "admit_audit_password": "pw", "admit_audit_image": "img"},
                  f"- ansible.builtin.template:\n    src: {src}\n    dest: {dest}\n")
        self.assertEqual(dest.read_text(), "ADMIT_AUDIT_PASSWORD=pw\nADMIT_AUDIT_IMAGE=img\n")


class Order(unittest.TestCase):
    def test_the_socket_line_is_written_after_env_and_before_admit_audit_starts(self):
        n = names()
        env = n.index("Append admit-audit env vars to /opt/mgmt-host/.env")
        hba = n.index("admit-audit's socket line in pg_hba.conf (admit_audit_db_socket)")
        up = n.index("docker compose up -d admit-audit (overlay-aware, service-scoped)")
        self.assertLess(env, hba)
        self.assertLess(hba, up)
        task = task_named("admit-audit's socket line in pg_hba.conf (admit_audit_db_socket)")
        self.assertEqual(task["ansible.builtin.include_tasks"], "{{ role_path }}/../../tasks/postgres-a-hba.yml")
        self.assertEqual(task["when"], "admit_audit_db_socket | default(false)")
        # The default run: no blocks of its own, so the writer renders
        # postgres_a_socket_clients into its local block.
        self.assertNotIn("vars", task)


if __name__ == "__main__":
    unittest.main()
