"""PUBLIC holds no EXECUTE on Spock's functions or procedures.

Wherever goat creates the spock extension outside a test, the same statement
revokes PUBLIC's EXECUTE on every routine in schema spock; the replicator holds
its own grant. The monitoring login reads only the spock tables its queries
read, and the exporter's queries call no Spock function. The runtime proof is
ops/postgres/spock/tests/exporter-every-database/run.sh.

Run: python3 -m unittest tests/test_spock_public_execute.py -v
"""
import importlib.util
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
OBS_QUERIES = "ops/compose/goat-obs/postgres-exporter/queries.yml"
SITE_BOOTSTRAP = "ops/ansible/site-bootstrap.yml"
ROLE_HOSTS = "ops/scripts/observability-role-hosts.py"
OBS_ROLE = "ops/ansible/roles/observability/tasks/main.yml"
MESH_DEFAULTS = "ops/ansible/roles/spock-mesh-peering/defaults/main.yml"
ORY_DEFAULTS = "ops/ansible/roles/ory-narrow-repset/defaults/main.yml"
VERIFY = "ops/scripts/spock-ddl-verify.sh"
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
        self.assertGreaterEqual(sites, 3, "fewer spock creation sites than expected; the scan is broken")

    def test_exporter_queries_call_no_spock_function(self):
        for path in (QUERIES, OBS_QUERIES):
            sql = "\n".join(q["query"] for q in yaml.safe_load(read(path)).values()
                            if isinstance(q, dict) and "query" in q)
            calls = sorted(set(re.findall(r"spock\.[a-z_]+\s*\(", sql)))
            self.assertEqual(calls, [], f"{path} calls Spock functions; the monitoring login holds no EXECUTE")
            read_tables = set(re.findall(r"spock\.([a-z_]+)", sql))
            self.assertLessEqual(read_tables, MONITORING_TABLES,
                                 f"{path} reads spock tables the monitoring login is not granted")

    def test_exporter_hosts_follow_site_bootstrap(self):
        # The deploy step that copies the exporter's queries runs on the hosts
        # observability-role-hosts.py prints; they must be the hosts
        # site-bootstrap.yml applies the observability role on.
        play = read(SITE_BOOTSTRAP)
        at = play.index("name: observability\n")
        when = re.findall(r"^\s+- (\S.*)$", play[at:at + 400].split("when:", 1)[1], re.M)[:2]
        self.assertEqual(when, ["has_mgmt_api | default(false) | bool", "not (has_obs_host | default(false) | bool)"],
                         f"{SITE_BOOTSTRAP} changed where the observability role runs; change {ROLE_HOSTS} with it")
        spec = importlib.util.spec_from_file_location("role_hosts", os.path.join(REPO, ROLE_HOSTS))
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        inv = {"_meta": {"hostvars": {
                   "a1": {"has_mgmt_api": True, "has_obs_host": False},
                   "b1": {"has_mgmt_api": True, "has_obs_host": True},
                   "c1": {"has_mgmt_api": "yes"},
                   "d1": {},
                   "o1": {"has_mgmt_api": "false"}}},
               "net_a": {"hosts": ["a1"]}, "net_b": {"hosts": ["b1"]},
               "net_c": {"children": ["net_c_core"]}, "net_c_core": {"hosts": ["c1", "d1"]},
               "net_o": {"hosts": ["o1"]}}
        self.assertEqual(mod.select(inv, ["net_a", "net_b", "net_c", "net_o"]), ["a1", "c1"])
        self.assertEqual(mod.select(inv, ["net_missing", "net_a"]), ["a1"])
        # "!group" leaves that group's hosts out, wherever it stands, as an ansible pattern does.
        self.assertEqual(mod.select(inv, ["net_a", "net_c", "!net_c"]), ["a1"])
        self.assertEqual(mod.select(inv, ["!net_c_core", "net_a", "net_c"]), ["a1"])
        self.assertEqual(mod.select(inv, ["net_a", "net_c", "!net_missing"]), ["a1", "c1"])

    def test_monitoring_is_granted_only_the_tables_it_reads(self):
        role = read(OBS_ROLE)
        self.assertNotIn("GRANT SELECT ON ALL TABLES IN SCHEMA spock", role)
        self.assertNotIn("GRANT SELECT ON TABLES TO {{ pg_monitoring_role }}", role)
        listed = re.search(r"ARRAY\[('[a-z_]+'(?:, '[a-z_]+')*)\]", role)
        self.assertIsNotNone(listed, f"{OBS_ROLE} no longer lists the tables it grants")
        self.assertEqual(set(re.findall(r"'([a-z_]+)'", listed.group(1))), MONITORING_TABLES)
        for script, var in (("ops/scripts/spock-monitoring-grants.sh", "TABLES"), (VERIFY, "MON_TABLES")):
            got = re.search(r'^%s="([^"]*)"' % var, read(script), re.M)
            self.assertIsNotNone(got, f"{script} no longer lists the monitoring tables ({var})")
            self.assertEqual(set(re.findall(r"'([a-z_]+)'", got.group(1))), MONITORING_TABLES,
                             f"{script} and {OBS_ROLE} list different monitoring tables")

    def test_replicator_routine_lists_are_one_list(self):
        mesh = yaml.safe_load(read(MESH_DEFAULTS))["spock_mesh_replicator_routines"]
        ory = yaml.safe_load(read(ORY_DEFAULTS))["ory_spock_replicator_routines"]
        self.assertEqual(mesh, ory, f"{MESH_DEFAULTS} and {ORY_DEFAULTS} list different replicator routines")
        listed = re.search(r'^ROUTINES="([^"]*)"', read(VERIFY), re.M)
        self.assertIsNotNone(listed, f"{VERIFY} no longer lists the replicator's routines")
        self.assertEqual(listed.group(1).splitlines(), mesh, f"{VERIFY} and {MESH_DEFAULTS} list different replicator routines")
        admin = "ops/ansible/files/admin-stores-shared-database.sh"
        listed = re.search(r'^\s*ROUTINES="([^"]*)"', read(admin), re.M)
        self.assertIsNotNone(listed, f"{admin} no longer lists the replicator's routines")
        self.assertEqual(listed.group(1).splitlines(), mesh, f"{admin} and {MESH_DEFAULTS} list different replicator routines")
        self.assertFalse([r for r in mesh if "replicate_ddl" in r], "the replicator may not call spock.replicate_ddl")

    def test_no_grant_on_every_spock_function(self):
        grant_all = re.compile(r"GRANT\s+EXECUTE\s+ON\s+(ALL\s+(FUNCTIONS|ROUTINES)\s+IN\s+SCHEMA\s+spock|FUNCTIONS\s+TO)", re.I)
        for path in tracked("ops"):
            if is_test(path):
                continue
            for i, line in enumerate(read(path).splitlines()):
                self.assertIsNone(grant_all.search(line),
                                  f"{path}:{i + 1} grants EXECUTE on every Spock function: {line.strip()}")


if __name__ == "__main__":
    unittest.main()
