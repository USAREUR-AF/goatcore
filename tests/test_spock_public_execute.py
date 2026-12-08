"""PUBLIC holds no EXECUTE on Spock's functions or procedures.

Wherever goat creates the spock extension outside a test, the same statement
revokes PUBLIC's EXECUTE on every routine in schema spock; the replicator holds
its own grant. The monitoring login reads only the spock tables its queries
read, and the exporter's queries call no Spock function. The runtime proof is
ops/postgres/spock/tests/exporter-every-database/run.sh.

Run: python3 -m unittest tests/test_spock_public_execute.py -v
"""
import os
import re
import subprocess
import unittest

import yaml

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CREATE = re.compile(r"CREATE EXTENSION (IF NOT EXISTS )?spock\b", re.I)
REVOKE = "REVOKE EXECUTE ON ALL ROUTINES IN SCHEMA spock FROM PUBLIC"
# A test fixture that stands up a throwaway database.
FIXTURES = {"ops/identity/spock_site_fixture.py"}
QUERIES = "ops/compose/mgmt-host/monitoring/postgres-exporter-queries.yml"
OBS_ROLE = "ops/ansible/roles/observability/tasks/main.yml"
MONITORING_TABLES = {"subscription", "local_node", "local_sync_status", "resolutions", "exception_log"}


def tracked(*pathspec):
    out = subprocess.run(["git", "-C", REPO, "ls-files", "--", *pathspec],
                         capture_output=True, text=True, check=True).stdout
    return out.split()


def is_test(path):
    parts = path.split("/")
    return "tests" in parts or "test" in parts or os.path.basename(path).startswith("test_") \
        or path.endswith(".md") or path in FIXTURES


def read(path):
    with open(os.path.join(REPO, path), encoding="utf-8", errors="replace") as f:
        return f.read()


class SpockPublicExecute(unittest.TestCase):
    def test_every_creation_revokes_public_execute(self):
        sites = 0
        for path in tracked("ops"):
            if is_test(path):
                continue
            lines = read(path).splitlines()
            for i, line in enumerate(lines):
                if not CREATE.search(line) or line.lstrip().startswith(("--", "#")):
                    continue
                sites += 1
                window = "\n".join(lines[i:i + 3])
                self.assertIn(REVOKE, window,
                              f"{path}:{i + 1} creates the spock extension without revoking "
                              f"PUBLIC's EXECUTE in the same statement ({REVOKE})")
        self.assertGreaterEqual(sites, 4, "fewer spock creation sites than expected; the scan is broken")

    def test_exporter_queries_call_no_spock_function(self):
        sql = "\n".join(q["query"] for q in yaml.safe_load(read(QUERIES)).values()
                        if isinstance(q, dict) and "query" in q)
        calls = sorted(set(re.findall(r"spock\.[a-z_]+\s*\(", sql)))
        self.assertEqual(calls, [], f"{QUERIES} calls Spock functions; the monitoring login holds no EXECUTE")
        read_tables = set(re.findall(r"spock\.([a-z_]+)", sql))
        self.assertLessEqual(read_tables, MONITORING_TABLES,
                             f"{QUERIES} reads spock tables the monitoring login is not granted")

    def test_monitoring_is_granted_only_the_tables_it_reads(self):
        role = read(OBS_ROLE)
        self.assertNotIn("GRANT SELECT ON ALL TABLES IN SCHEMA spock", role)
        self.assertNotIn("GRANT SELECT ON TABLES TO {{ pg_monitoring_role }}", role)
        listed = re.search(r"ARRAY\[('[a-z_]+'(?:, '[a-z_]+')*)\]", role)
        self.assertIsNotNone(listed, f"{OBS_ROLE} no longer lists the tables it grants")
        self.assertEqual(set(re.findall(r"'([a-z_]+)'", listed.group(1))), MONITORING_TABLES)


if __name__ == "__main__":
    unittest.main()
