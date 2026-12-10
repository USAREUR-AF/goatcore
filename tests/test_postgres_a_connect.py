"""Each of postgres-a's databases admits only the roles that need it (ADR 1323 decision 2).

ops/ansible/files/postgres-a-connect.py, run by ops/ansible/postgres-a-connect.yml:
for each database in postgres_a_database_connect it grants CONNECT to the roles
named, revokes CONNECT and TEMPORARY from PUBLIC and CREATE on schema public
from PUBLIC, and refuses while a role that would lose CONNECT has a session
open there. Checked here without a server: the plan from a given server state,
the SQL it runs, the refusals of a malformed spec, the playbook and the
group_vars map. ops/postgres/spock/tests/database-connect/run.sh runs it
against the postgres-spock image.

Run: python3 -m pytest tests/test_postgres_a_connect.py
"""
import importlib.util
from pathlib import Path
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "ops/ansible/files/postgres-a-connect.py"
PLAY = ROOT / "ops/ansible/postgres-a-connect.yml"
GROUP_VARS = ROOT / "ops/ansible/group_vars/all.yml"

spec = importlib.util.spec_from_file_location("postgres_a_connect", SCRIPT)
conn = importlib.util.module_from_spec(spec)
spec.loader.exec_module(conn)


def db(owner="postgres", public=True, public_create=False, own_grant=(), sessions=()):
    return {"owner": owner, "public": public, "public_create": public_create,
            "own_grant": list(own_grant), "sessions": list(sessions)}


ROLES = ["postgres", "monitoring", "admit_audit", "replicator", "spire", "other"]


class Plan(unittest.TestCase):
    def test_grants_the_named_roles_and_revokes_public(self):
        now = {"roles": ROLES, "databases": {"netbird": db(public_create=True)}}
        p = conn.plan({"databases": {"netbird": ["monitoring", "admit_audit"]}, "apply": False}, now)
        self.assertEqual(p["databases"]["netbird"],
                         {"grant": ["admit_audit", "monitoring"], "revoke_public": True,
                          "revoke_public_create": True, "missing_roles": []})
        self.assertTrue(p["changed"])
        self.assertEqual(conn.statements(p), [
            ("postgres", 'GRANT CONNECT ON DATABASE "netbird" TO "admit_audit"'),
            ("postgres", 'GRANT CONNECT ON DATABASE "netbird" TO "monitoring"'),
            ("postgres", 'REVOKE CONNECT, TEMPORARY ON DATABASE "netbird" FROM PUBLIC'),
            ("netbird", "REVOKE CREATE ON SCHEMA public FROM PUBLIC")])

    def test_a_closed_database_with_its_grants_in_place_changes_nothing(self):
        now = {"roles": ROLES, "databases": {"netbird": db(public=False, own_grant=["monitoring"])}}
        p = conn.plan({"databases": {"netbird": ["monitoring"]}, "apply": True}, now)
        self.assertFalse(p["changed"])
        self.assertEqual(conn.statements(p), [])

    def test_the_owner_is_never_granted_and_a_missing_role_or_database_is_skipped(self):
        now = {"roles": ROLES, "databases": {"spire": db(owner="spire")}}
        p = conn.plan({"databases": {"spire": ["spire", "monitoring", "portal"], "hydra": ["monitoring"]},
                       "apply": False}, now)
        self.assertEqual(p["databases"]["spire"]["grant"], ["monitoring"])
        self.assertEqual(p["databases"]["spire"]["missing_roles"], ["portal"])
        self.assertEqual(p["skipped_databases"], ["hydra"])

    def test_a_session_of_a_role_that_would_lose_connect_refuses(self):
        now = {"roles": ROLES, "databases": {"netbird": db(sessions=["other", "monitoring"])}}
        p = conn.plan({"databases": {"netbird": ["monitoring"]}, "apply": True}, now)
        self.assertEqual(p["refused"], [["netbird", "other"]])
        self.assertFalse(p["changed"])

    def test_sessions_of_the_owner_and_of_roles_with_their_own_grant_do_not_refuse(self):
        now = {"roles": ROLES, "databases": {"spire": db(owner="spire", own_grant=["replicator"],
                                                        sessions=["spire", "replicator"])}}
        p = conn.plan({"databases": {"spire": []}, "apply": True}, now)
        self.assertEqual(p["refused"], [])


class Spec(unittest.TestCase):
    def test_malformed_specs_are_refused(self):
        for bad in ({"databases": {"netbird": ["monitoring"]}},
                    {"databases": [], "apply": False},
                    {"databases": {"netbird": "monitoring"}, "apply": False},
                    {"databases": {"net bird": []}, "apply": False},
                    {"databases": {"netbird": ["Monitoring"]}, "apply": False},
                    {"databases": {"netbird": ["public"]}, "apply": False},
                    {"databases": {"netbird": ["x;DROP"]}, "apply": False}):
            with self.subTest(bad=bad):
                with self.assertRaises(conn.Refused):
                    conn.check_spec(bad)

    def test_a_well_formed_spec_is_accepted(self):
        conn.check_spec({"databases": {"netbird": ["monitoring", "admit_audit"], "spire": []}, "apply": False})


class Playbook(unittest.TestCase):
    def test_the_play_previews_unless_apply_is_set(self):
        play = yaml.safe_load(PLAY.read_text())[0]
        self.assertIs(play["vars"]["postgres_a_connect_apply"], False)
        script = next(t for t in play["tasks"] if "ansible.builtin.script" in t)
        self.assertIn("postgres-a-connect.py", script["ansible.builtin.script"]["cmd"])
        self.assertIn("'apply': postgres_a_connect_apply", script["ansible.builtin.script"]["cmd"])

    def test_group_vars_name_every_service_role_with_its_database(self):
        m = yaml.safe_load(GROUP_VARS.read_text())["postgres_a_database_connect"]
        replicator = "{{ spock_mesh_replicator_user | default('replicator') }}"
        self.assertEqual(set(m["netbird"]), {"monitoring", "admit_audit", "portal", replicator})
        self.assertEqual(set(m["kratos"]), {"monitoring", "goat_identity_revoker", replicator})
        self.assertEqual(set(m["hydra"]), {"monitoring", replicator})
        for name, roles in m.items():
            with self.subTest(database=name):
                self.assertIn("monitoring", roles)
                conn.check_spec({"databases": {name: [r for r in roles if r != replicator]}, "apply": False})


if __name__ == "__main__":
    unittest.main()
