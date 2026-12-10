#!/usr/bin/env python3
"""goatbuilder import's hub read gives each element's enrolment and standing
revocations. ops/ansible/files/import-read/*.sql are run as import-read.yml runs
them (psql -X -qAt, ON_ERROR_STOP, search_path pg_catalog, the same variables)
against a postgres:16 container holding stand-ins for the tables they read,
with the real revocation guards of ops/postgres/spock/revocation-guard
installed, so goat_revoked decides what stands. One case runs import-read.yml
on localhost against the container. Skips without docker, unless
GOAT_TEST_REQUIRE_DOCKER=1; the play's case skips without ansible-playbook,
unless GOAT_TEST_REQUIRE_ANSIBLE=1."""
import json
import os
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "ops/ansible/files/import-read"
GUARDS = ROOT / "ops/postgres/spock/revocation-guard"
NAME = f"import-read-test-{os.getpid()}"
HELD = "00000000-0000-4000-8000-000000000001"
OFF = "00000000-0000-4000-8000-000000000002"
GONE = "00000000-0000-4000-8000-000000000003"
HOLD = "phoenix-import-hold:" + "a" * 64


def docker(*args, stdin=None, check=True):
    return subprocess.run(["docker", *args], input=stdin, capture_output=True, text=True, check=check)


def admin(db, sql):
    r = docker("exec", "-i", "-u", "postgres", NAME, "psql", "-X", "-qAt", "-v", "ON_ERROR_STOP=1", "-d", db,
               "-f", "-", stdin=sql, check=False)
    if r.returncode != 0:
        raise AssertionError(f"setup psql -d {db} exited {r.returncode}: {r.stderr}")
    return r.stdout.strip()


def read(db, sql, **vars_):
    argv = ["exec", "-i", "-u", "postgres", "-e",
            "PGOPTIONS=-c search_path=pg_catalog,pg_temp -c restrict_nonsystem_relation_kind=view,foreign-table "
            "-c standard_conforming_strings=on -c role=none",
            NAME, "psql", "-X", "-qAt", "-v", "ON_ERROR_STOP=1", "-d", db]
    for k, v in vars_.items():
        argv += ["-v", f"{k}={v}"]
    r = docker(*argv, "-f", "-", stdin=sql, check=False)
    if r.returncode != 0:
        raise AssertionError(f"psql -d {db} exited {r.returncode}: {r.stderr}")
    return json.loads(r.stdout.strip())


@unittest.skipUnless(shutil.which("docker") or os.environ.get("GOAT_TEST_REQUIRE_DOCKER") == "1", "docker is required")
class ImportReads(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        docker("run", "--rm", "-d", "--name", NAME, "-e", "POSTGRES_PASSWORD=x", "postgres:16")
        for _ in range(90):
            if docker("exec", NAME, "pg_isready", "-h", "127.0.0.1", "-U", "postgres", check=False).returncode == 0:
                break
            time.sleep(1)
        else:
            docker("rm", "-fv", NAME, check=False)
            raise AssertionError("postgres did not start")
        time.sleep(2)
        for db in ("kratos", "netbird", "portal_registry", "bare"):
            admin("postgres", f"CREATE DATABASE {db};")
        admin("kratos", f"""
            CREATE TABLE identities(id uuid PRIMARY KEY, state text NOT NULL, state_changed_at timestamptz);
            CREATE TABLE sessions(id text PRIMARY KEY, identity_id uuid);
            INSERT INTO identities VALUES ('{HELD}', 'active', now()), ('{OFF}', 'active', now());""")
        admin("kratos", (GUARDS / "kratos.sql").read_text())
        admin("kratos", "SELECT goat_revocation_kinds_reconcile(jsonb_build_array(goat_revocation_kinds_report()));")
        admin("kratos", f"SELECT goat_rebuild_hold_identity('{HELD}', '{HOLD}'); SELECT goat_rebuild_hold_identity('{OFF}', '{HOLD}');"
                        f" SELECT goat_revoke_identity('{OFF}', 'offboard-operator');")
        admin("netbird", """
            CREATE TABLE setup_keys(id text PRIMARY KEY, revoked boolean NOT NULL DEFAULT false);
            CREATE TABLE users(id text PRIMARY KEY, blocked boolean NOT NULL DEFAULT false);
            CREATE TABLE peers(id text PRIMARY KEY, user_id text, key text, peer_status_login_expired boolean NOT NULL DEFAULT false);
            INSERT INTO peers VALUES ('p-ok', 'u', 'wg-ok', false), ('p-held', 'u', 'wg-held', false);""")
        admin("netbird", (GUARDS / "netbird.sql").read_text())
        admin("netbird", "INSERT INTO goat_revocations(kind, subject_id, action, actor) VALUES ('netbird.peer.deleted', 'p-held', 'revoke', 'x');")
        admin("portal_registry", """
            CREATE TABLE slots(slot_id text PRIMARY KEY, assigned_to text, revoked_at bigint);
            CREATE TABLE slot_leaves(slot_id text, generation bigint, serial text, superseded_at bigint);
            INSERT INTO slots VALUES ('s-ok', 'x', NULL), ('s-rev', 'x', 5), ('s-free', NULL, NULL);
            INSERT INTO slot_leaves VALUES ('s-ok', 1, '01', 9), ('s-ok', 2, '02', NULL);""")
        admin("bare", "CREATE TABLE identities(id uuid PRIMARY KEY, state text NOT NULL); CREATE TABLE peers(id text PRIMARY KEY, key text);")

    @classmethod
    def tearDownClass(cls):
        docker("rm", "-fv", NAME, check=False)

    def test_people_standing_kinds_leave_out_the_import_hold(self):
        rows = {r["id"]: r for r in read("kratos", (SQL / "kratos.sql").read_text(), ids=json.dumps([HELD, OFF, GONE]))}
        self.assertEqual((rows[HELD]["present"], rows[HELD]["standing"]), (True, []), "the import's own hold counted as a revocation")
        self.assertEqual(rows[OFF]["standing"], ["kratos.identity"])
        self.assertEqual((rows[GONE]["present"], rows[GONE]["state"]), (False, None))

    def test_peers_and_slots(self):
        rows = {r["id"]: r for r in read("netbird", (SQL / "netbird.sql").read_text(), ids=json.dumps(["p-ok", "p-held", "p-none"]))}
        self.assertEqual((rows["p-ok"]["key"], rows["p-ok"]["standing"]), ("wg-ok", []))
        # A delete recorded in the ledger removes the peer here and stands.
        self.assertEqual((rows["p-held"]["present"], rows["p-held"]["standing"]), (False, ["netbird.peer.deleted"]))
        self.assertFalse(rows["p-none"]["present"])
        rows = {r["id"]: r for r in read("portal_registry", (SQL / "portal.sql").read_text(), schema="public",
                                           ids=json.dumps(["s-ok", "s-rev", "s-free"]))}
        self.assertEqual((rows["s-ok"]["present"], rows["s-ok"]["revoked"], rows["s-ok"]["serial"]), (True, False, "02"))
        self.assertTrue(rows["s-rev"]["revoked"])
        self.assertFalse(rows["s-free"]["present"])

    def test_no_guard_reads_standing_as_null(self):
        for sql in ("kratos.sql", "netbird.sql"):
            rows = read("bare", (SQL / sql).read_text(), ids=json.dumps(["00000000-0000-4000-8000-000000000009"]))
            self.assertIsNone(rows[0]["standing"], sql)

    def test_the_play_writes_each_stores_rows(self):
        if not shutil.which("ansible-playbook"):
            if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
                self.fail("ansible-playbook is required")
            self.skipTest("ansible-playbook is required")
        with tempfile.TemporaryDirectory() as d:
            ev = {"import_read_group": "localhost", "import_read_people": [HELD], "import_read_peers": ["p-ok"],
                  "import_read_slots": ["s-ok"], "import_read_dest": d, "spock_mesh_postgres_container": NAME,
                  "ansible_connection": "local", "ansible_become": False, "ansible_python_interpreter": shutil.which("python3")}
            r = subprocess.run(["ansible-playbook", "-i", "localhost,", "import-read.yml", "-e", json.dumps(ev)],
                               cwd=ROOT / "ops/ansible", capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-2000:])
            got = {f.stem: json.loads(f.read_text()) for f in Path(d).glob("*.json")}
            self.assertEqual(sorted(got), ["kratos", "netbird", "portal"])
            self.assertEqual(got["kratos"][0]["standing"], [])
            self.assertEqual(got["portal"][0]["serial"], "02")
            for f in Path(d).glob("*.json"):
                self.assertEqual(f.stat().st_mode & 0o777, 0o600, f.name)


if __name__ == "__main__":
    unittest.main()
