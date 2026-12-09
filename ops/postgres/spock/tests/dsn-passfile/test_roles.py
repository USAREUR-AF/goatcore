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


def task(path, name_part):
    return next(t for t in yaml.safe_load(path.read_text()) if name_part in t.get("name", ""))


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
                    if role == "spock-mesh-peering":
                        # One DSN per node, built once (tests/dsn-tls renders it).
                        self.assertRegex(dsn, r"^\{\{ spock_mesh_db_dsns\[[a-z_.]+\] \}\}$", where)
                        continue
                    # Built in a fact per DSN (tests/dsn-tls renders both forms).
                    self.assertIn(dsn, ("{{ ory_spock_local_dsn }}", "{{ ory_spock_sub_peer_dsn }}"), where)
        built = next(t for t in yaml.safe_load((ROLES / "spock-mesh-peering/tasks/per-database.yml").read_text())
                     if "spock_mesh_db_dsns" in t.get("ansible.builtin.set_fact", {}))
        tail = built["ansible.builtin.set_fact"]["spock_mesh_db_dsns"]
        self.assertNotIn("password=", tail)
        self.assertIn("' passfile=' ~ spock_mesh_replicator_passfile ~ ' require_auth=scram-sha-256'", tail)
        ory_auth = task(ROLES / "ory-narrow-repset/tasks/main.yml", "the TLS part of this node's own DSN")
        self.assertIn("'passfile=' ~ ory_spock_replicator_passfile ~ ' require_auth=scram-sha-256'",
                      ory_auth["ansible.builtin.set_fact"]["ory_spock_local_dsn_auth"])
        ory_peer = task(ROLES / "ory-narrow-repset/tasks/per_subscription.yml", "the peer's DSN")
        self.assertIn("' passfile=' ~ ory_spock_replicator_passfile ~ ' require_auth=scram-sha-256'",
                      ory_peer["ansible.builtin.set_fact"]["ory_spock_sub_peer_dsn"])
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
        # The address part is set on one of two branches (TLS or not); the
        # sign-in part is appended after both, at the function's top level, so
        # no path skips require_auth.
        self.assertRegex(body, r'\n  fi\n  conninfo\+="\S.*require_auth=scram-sha-256"\n')
        self.assertEqual(body.count("conninfo="), 2, "the address part is set on two branches only")
        self.assertEqual(body.count("require_auth"), 1, "one sign-in part for every path")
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
