#!/usr/bin/env python3
"""The Spock roles write no password into a DSN, and prove the password file first.

Reads spock-mesh-peering and ory-narrow-repset as written, and the mgmt-host
compose file:
  - no DSN either role writes carries password=; each names the role's
    password-file variable and require_auth=scram-sha-256
  - each role includes the shared password-file tasks before the tasks that
    create or rewrite DSNs, and includes the shared heal for every database
  - postgres-a mounts the password file's directory read-only at the same path
    both roles name
  - spock-drift-watch connects to a peer only with require_auth=scram-sha-256
    in the connection string, and its play refuses a replicator peer without
    the same password file

The Spock behaviour itself is measured by run.sh in this directory.
"""
from pathlib import Path
import re
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[5]
ROLES = ROOT / "ops/ansible/roles"
DSN = re.compile(r"(?:dsn|provider_dsn)\s*:=\s*'([^']*)'", re.S)
ROLE_VARS = {"spock-mesh-peering": "spock_mesh_replicator_passfile",
             "ory-narrow-repset": "ory_spock_replicator_passfile"}


def task_names(path):
    return [t.get("name", "") for t in yaml.safe_load(path.read_text())]


class SpockDsnPasswordFile(unittest.TestCase):
    def test_no_dsn_carries_a_password(self):
        found = 0
        for role, var in ROLE_VARS.items():
            for f in sorted((ROLES / role / "tasks").glob("*.yml")):
                for dsn in DSN.findall(f.read_text()):
                    found += 1
                    where = f"{f.relative_to(ROOT)}: {' '.join(dsn.split())}"
                    self.assertNotIn("password=", dsn, where)
                    self.assertIn(f"passfile={{{{ {var} }}}}", dsn, where)
                    self.assertIn("require_auth=scram-sha-256", dsn, where)
        self.assertEqual(found, 6, "the roles create six DSNs (4 spock-mesh-peering, 2 ory-narrow-repset)")

    def test_password_file_before_dsns_and_heal_per_database(self):
        cases = [("spock-mesh-peering", "main.yml", "per-database.yml",
                  "spock-mesh | the replicator's password file on this host and each peer",
                  "spock-mesh | run the full peering pass for each federated database"),
                 ("ory-narrow-repset", "main.yml", "per_db.yml",
                  "ory-narrow-repset | the replicator's password file on this host",
                  "ory-narrow-repset | install + populate per database")]
        for role, main, per_db, passfile_task, per_db_task in cases:
            names = task_names(ROLES / role / "tasks" / main)
            self.assertIn(passfile_task, names, role)
            self.assertLess(names.index(passfile_task), names.index(per_db_task), role)
            tasks = yaml.safe_load((ROLES / role / "tasks" / main).read_text())
            inc = next(t for t in tasks if t.get("name") == passfile_task)
            self.assertTrue(inc["ansible.builtin.include_tasks"].endswith("/tasks/spock-replicator-passfile.yml"), role)
            self.assertEqual(inc["vars"]["srp_path"], f"{{{{ {ROLE_VARS[role]} }}}}", role)
            heals = [t for t in yaml.safe_load((ROLES / role / "tasks" / per_db).read_text())
                     if str(t.get("ansible.builtin.include_tasks", "")).endswith("/tasks/spock-dsn-passfile-heal.yml")]
            self.assertEqual(len(heals), 1, f"{role}/{per_db} includes the heal once")
            self.assertEqual(heals[0]["vars"]["sdh_passfile"], f"{{{{ {ROLE_VARS[role]} }}}}", role)

    def test_postgres_a_mounts_the_password_file_directory(self):
        paths = set()
        for role, var in ROLE_VARS.items():
            paths.add(yaml.safe_load((ROLES / role / "defaults/main.yml").read_text())[var])
        self.assertEqual(len(paths), 1, f"both roles name one password file: {paths}")
        directory = str(Path(paths.pop()).parent)
        compose = yaml.safe_load((ROOT / "ops/compose/mgmt-host/docker-compose.yml").read_text())
        self.assertIn(f"{directory}:{directory}:ro", compose["services"]["postgres-a"]["volumes"])

    def test_drift_watch_pins_scram_and_the_replicator_uses_the_file(self):
        role = ROLES / "spock-drift-watch"
        script = (role / "files/spock-drift-watch.sh").read_text()
        body = script[script.index("\npeer_sql() {"):]
        body = body[:body.index("\n}\n")]
        calls = re.findall(r"psql \\\n\s*(.*)", body)
        self.assertEqual(len(calls), 4, "peer_sql runs psql on four paths")
        for c in calls:
            self.assertTrue(c.startswith('-w -d "$conninfo"'), c)
        self.assertRegex(body, r'\n  conninfo="\S.*require_auth=scram-sha-256"\n')
        self.assertEqual(body.count("conninfo="), 1, "the connection string is set once")
        self.assertIn("does not know require_auth", script)
        defaults = yaml.safe_load((role / "defaults/main.yml").read_text())
        self.assertEqual(defaults["spock_drift_watch_replicator_passfile"],
                         yaml.safe_load((ROLES / "spock-mesh-peering/defaults/main.yml").read_text())[ROLE_VARS["spock-mesh-peering"]])
        # The assert covers every peer, set or derived from the Spock wiring.
        check = next(t for t in yaml.safe_load((role / "tasks/peers.yml").read_text())
                     if "ansible.builtin.assert" in t)
        self.assertEqual(check["loop"], "{{ spock_drift_watch_peer_list }}")
        self.assertIn("item.user not in ['replicator', spock_drift_watch_peer_user] or item.passfile is defined",
                      check["ansible.builtin.assert"]["that"])


if __name__ == "__main__":
    unittest.main()
