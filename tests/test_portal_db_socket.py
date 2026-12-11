"""goat-zenoh-portal on postgres-a's Unix socket (portal_db_socket; ADR 1323
decision 2; docs/design/validated-encryption-every-hop.md row 5).

Checked:
  - the gate (roles/goat-zenoh-portal-store/tasks/db-socket-gate.yml): false
    passes with nothing listed; true passes when postgres_a_socket_clients
    names the portal once per database it reads (the registry's, and NetBird's
    with the ledger on), with its role and uid; refused: a non-boolean, the
    sqlite store, portal_db_tls on, uid 0 or 26, an entry missing, one with
    another role or uid;
  - the live checks (tasks/db-socket.yml), against a stand-in docker: the
    volume name comes from postgres-a's mount; refused before anything else
    when the socket is not in the postgres-a-run volume, or when postgres-a has
    not loaded a scram-sha-256 line for the portal on each database above its
    first local rule for every role;
  - the renders (portal.env.j2, docker-compose.yml.j2): both DSNs name the
    socket, keep the password and the shared database's search_path; the
    compose file gains the uid, the read-only mount and the external volume
    and nothing else; switched off, both files are byte-identical to the
    default.

Run: python3 -m pytest tests/test_portal_db_socket.py
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import textwrap
import unittest

ROOT = Path(__file__).resolve().parents[1]
STORE = ROOT / "ops/ansible/roles/goat-zenoh-portal-store"
PORTAL = ROOT / "ops/ansible/roles/goat-zenoh-portal"

ENTRY = {"name": "goat-zenoh-portal", "database": "portal_registry", "role": "portal", "uid": 65532}
LEDGER = dict(ENTRY, database="netbird")

FAKE_DOCKER = textwrap.dedent("""\
    #!/usr/bin/env python3
    import json, os, sys
    a = sys.argv[1:]
    with open(os.environ["FAKE_DOCKER_LOG"], "a") as log:
        log.write(json.dumps(a) + "\\n")
    if a[:1] == ["inspect"]:
        print(os.environ.get("FAKE_MOUNT", ""))
    elif a[:2] == ["exec", "postgres-a"]:
        sys.stdout.write(os.environ.get("FAKE_RULES", ""))
    else:
        sys.exit(9)
    """)

RULES = ("portal_registry portal scram-sha-256\n"
         "netbird portal scram-sha-256\n"
         "all all peer\n"
         "all all peer\n")


def need_ansible(case):
    if shutil.which("ansible-playbook"):
        return
    if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
        case.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
    case.skipTest("ansible-playbook is required")


class Play(unittest.TestCase):
    def setUp(self):
        need_ansible(self)
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        (self.tmp / "bin").mkdir()
        tool = self.tmp / "bin" / "docker"
        tool.write_text(FAKE_DOCKER)
        tool.chmod(0o755)
        self.log = self.tmp / "docker.log"
        self.log.write_text("")

    def play(self, task_file, vars_, ok=True, **fake):
        defaults = (STORE / "defaults/main.yml").as_posix()
        v = {"portal_store": "postgres", "portal_db_tls": False, "portal_db_socket": True,
             "site_id": "zagros", "portal_db_path": "/var/lib/goat-zenoh-portal/registry.db",
             "portal_image": "registry.example/portal@sha256:" + "0" * 64,
             "postgres_a_socket_clients": [ENTRY], **vars_}
        out = self.tmp / "facts.json"
        (self.tmp / "play.yml").write_text(textwrap.dedent(f"""\
            - hosts: localhost
              connection: local
              gather_facts: false
              vars_files: [{defaults}]
              tasks:
                - ansible.builtin.include_tasks: {STORE / 'tasks' / task_file}
                - ansible.builtin.copy:
                    content: "{{{{ {{'volume': portal_db_socket_volume}} | to_json }}}}"
                    dest: {out}
            """))
        env = dict(os.environ, PATH=f"{self.tmp / 'bin'}:{os.environ['PATH']}", ANSIBLE_NOCOLOR="1",
                   FAKE_DOCKER_LOG=str(self.log),
                   FAKE_MOUNT=fake.get("mount", "volume mgmt-host_postgres-a-run"),
                   FAKE_RULES=fake.get("rules", RULES))
        (self.tmp / "vars.json").write_text(json.dumps(v))
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-e", f"@{self.tmp / 'vars.json'}",
                            str(self.tmp / "play.yml")], env=env, capture_output=True, text=True)
        if ok:
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            return json.loads(out.read_text())
        self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertFalse(out.exists())
        return r.stdout

    def calls(self):
        return [json.loads(l) for l in self.log.read_text().splitlines()]


class Gate(Play):
    def test_off_needs_nothing(self):
        self.play("db-socket-gate.yml", {"portal_db_socket": False, "postgres_a_socket_clients": []})

    def test_on_with_the_entries_passes(self):
        self.play("db-socket-gate.yml", {})
        self.play("db-socket-gate.yml", {"portal_netbird_ledger_enabled": True,
                                         "postgres_a_socket_clients": [ENTRY, LEDGER]})
        self.play("db-socket-gate.yml", {"admin_stores_shared_database": True,
                                         "postgres_a_socket_clients": [dict(ENTRY, database="goat_admin")]})

    def test_refusals(self):
        cases = {
            "not a boolean": {"portal_db_socket": "yes"},
            "the sqlite store": {"portal_store": "sqlite"},
            "with portal_db_tls": {"portal_db_tls": True},
            "uid 0": {"portal_db_socket_uid": 0, "postgres_a_socket_clients": [dict(ENTRY, uid=0)]},
            "uid 26": {"portal_db_socket_uid": 26, "postgres_a_socket_clients": [dict(ENTRY, uid=26)]},
            "no entry": {"postgres_a_socket_clients": []},
            "the ledger's database missing": {"portal_netbird_ledger_enabled": True},
            "another role": {"postgres_a_socket_clients": [dict(ENTRY, role="monitoring")]},
            "another uid": {"postgres_a_socket_clients": [dict(ENTRY, uid=1000)]},
            "another database": {"postgres_a_socket_clients": [dict(ENTRY, database="netbird")]},
        }
        for what, vars_ in cases.items():
            with self.subTest(what):
                out = self.play("db-socket-gate.yml", vars_, ok=False)
                self.assertIn("Nothing was changed", out)
        self.assertEqual(self.calls(), [])


class Live(Play):
    def test_reads_the_volume_from_postgres_a_and_writes_nothing(self):
        got = self.play("db-socket.yml", {"portal_netbird_ledger_enabled": True})
        self.assertEqual(got["volume"], "mgmt-host_postgres-a-run")
        calls = self.calls()
        self.assertEqual([c[:2] for c in calls], [["inspect", "-f"], ["exec", "postgres-a"]])
        self.assertIn("SELECT", calls[1][-1])
        self.assertNotRegex(calls[1][-1], r"(?i)\b(insert|update|delete|alter|create|drop|reload)\b")

    def test_refusals(self):
        cases = {
            "no mount": {"mount": ""},
            "a bind mount": {"mount": "bind "},
            "another volume": {"mount": "volume mgmt-host_spire-server-run"},
            "no line for the portal": {"rules": "all all peer\n"},
            "the ledger's line missing": {"rules": "portal_registry portal scram-sha-256\nall all peer\n",
                                          "vars": {"portal_netbird_ledger_enabled": True}},
            "its line below the rule for every role": {"rules": "all all peer\nportal_registry portal scram-sha-256\n"},
            "peer, not a password": {"rules": "portal_registry portal peer\nall all peer\n"},
        }
        for what, fake in cases.items():
            with self.subTest(what):
                vars_ = fake.pop("vars", {})
                out = self.play("db-socket.yml", vars_, ok=False, **fake)
                self.assertIn("Nothing was changed", out)


class Render(unittest.TestCase):
    def setUp(self):
        need_ansible(self)
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)

    def render(self, vars_):
        base = {"site_id": "zagros-dev", "site_dns_zone": "example.test", "ghcr_org": "usareur-af",
                "portal_image": "registry.example/goat-zenoh-portal@sha256:" + "0" * 64,
                "portal_store": "postgres", "portal_db_password": "p@ss/w:rd'#$ %?&=",
                "role_path": str(PORTAL), **vars_}
        outdir = self.tmp / ("r" + str(len(list(self.tmp.glob("r*")))))
        outdir.mkdir()
        (self.tmp / "play.yml").write_text(textwrap.dedent(f"""\
            - hosts: localhost
              connection: local
              gather_facts: false
              vars_files: [{PORTAL / 'defaults/main.yml'}, {STORE / 'defaults/main.yml'}]
              tasks:
                - ansible.builtin.template:
                    src: {PORTAL / 'templates'}/{{{{ item }}}}.j2
                    dest: {outdir}/{{{{ item }}}}
                    mode: "0600"
                  loop: [portal.env, docker-compose.yml]
            """))
        (self.tmp / "vars.json").write_text(json.dumps(base))
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-e", f"@{self.tmp / 'vars.json'}",
                            str(self.tmp / "play.yml")],
                           env=dict(os.environ, ANSIBLE_NOCOLOR="1"), capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return (outdir / "portal.env").read_text(), (outdir / "docker-compose.yml").read_text()

    @staticmethod
    def dsn(env, key):
        return re.search(rf"(?m)^{key}=(.*)$", env).group(1)

    def test_off_is_the_default_byte_for_byte(self):
        self.assertEqual(self.render({}), self.render({"portal_db_socket": False}))

    def test_on_names_the_socket_in_both_dsns_and_mounts_it(self):
        on = {"portal_db_socket": True, "portal_db_socket_volume": "mgmt-host_postgres-a-run",
              "portal_netbird_ledger_enabled": True}
        env, compose = self.render(on)
        plain_env, plain_compose = self.render({"portal_netbird_ledger_enabled": True})
        db, ledger = self.dsn(env, "PORTAL_DB_DSN"), self.dsn(env, "PORTAL_NETBIRD_LEDGER_DSN")
        self.assertRegex(db, r"^postgres://portal:[A-Za-z0-9%._~-]+@/portal_registry\?host=/run/postgresql&sslmode=disable$")
        self.assertRegex(ledger, r"^postgres://portal:[A-Za-z0-9%._~-]+@/netbird\?host=/run/postgresql&sslmode=disable$")
        self.assertEqual(db.split("@")[0], self.dsn(plain_env, "PORTAL_DB_DSN").split("@")[0])
        strip = lambda e: re.sub(r"(?m)^PORTAL_(DB|NETBIRD_LEDGER)_DSN=.*$", "", e)
        self.assertEqual(strip(env), strip(plain_env))
        self.assertIn('    user: "65532:65532"\n', compose)
        self.assertIn('      - "postgres-a-socket:/run/postgresql:ro"\n', compose)
        self.assertRegex(compose, r'(?m)^volumes:\n(  #[^\n]*\n)*  postgres-a-socket:\n    external: true\n    name: "mgmt-host_postgres-a-run"\n')
        cut = re.sub(r'    # The uid postgres_a_socket_clients names[^\n]*\n(    #[^\n]*\n)*    user: "65532:65532"\n', "", compose)
        cut = re.sub(r"      # postgres-a's Unix socket, read only[^\n]*\n(      #[^\n]*\n)*      - \"postgres-a-socket:/run/postgresql:ro\"\n", "", cut)
        cut = re.sub(r"volumes:\n(  #[^\n]*\n)*  postgres-a-socket:\n    external: true\n    name: \"mgmt-host_postgres-a-run\"\n", "", cut)
        self.assertEqual(cut, plain_compose)

    def test_on_in_the_shared_database_keeps_the_search_path(self):
        env, _ = self.render({"portal_db_socket": True, "portal_db_socket_volume": "v",
                              "admin_stores_shared_database": True})
        self.assertRegex(self.dsn(env, "PORTAL_DB_DSN"),
                         r"^postgres://portal:[A-Za-z0-9%._~-]+@/goat_admin\?host=/run/postgresql&sslmode=disable&search_path=portal_registry$")


if __name__ == "__main__":
    unittest.main()
