"""The peer provenance backfill reads NetBird's events table only where it exists.

netbird_events is made with the other databases when Postgres first starts;
NetBird makes its events table when its activity store first opens. A site that
has not run NetBird yet, such as a joining node in its first pass with Spock, has
the database and no table, and a query of public.events there fails the play.
The backfill checks for the table as well as the database, and a site without
it takes the "nothing was backfilled, and why" path, which says which it is.
The SQL of each task is run against real Postgres by
ops/postgres/spock/tests/network-serial/peer-provenance.sh.
"""
import pathlib
import unittest

import jinja2
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
TASKS = ROOT / "ops/ansible/roles/spock-mesh-peering/tasks/peer-provenance-backfill.yml"

DB = "keeps NetBird's activity in netbird_events"
TABLE = "NetBird's events table is in netbird_events"
QUERY = "the peers this site's activity store says it enrolled"
WRITE = "write a row for each placed peer that has none"
WHY = "nothing was backfilled, and why"

SKIPPED = {"skipped": True, "changed": False}


def env():
    e = jinja2.Environment(undefined=jinja2.ChainableUndefined)
    e.filters["default"] = lambda v, d="", *_: d if v is None or isinstance(v, jinja2.Undefined) else v
    e.filters["trim"] = lambda v: str(v).strip()
    e.filters["rejectattr"] = lambda seq, attr, test, val: [x for x in seq if not (x.get(attr) == val)]
    e.filters["map"] = lambda seq, attribute: [_get(x, attribute) for x in seq]
    e.filters["join"] = lambda seq, sep="": sep.join(str(x) for x in seq)
    e.filters["list"] = list
    e.filters["length"] = len
    e.tests["skipped"] = lambda r: isinstance(r, dict) and r.get("skipped", False)
    return e


def _get(x, dotted):
    for part in dotted.split("."):
        x = x[part]
    return x


def when(task):
    w = task.get("when", True)
    return w if isinstance(w, list) else [w]


class EventsTable(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tasks = yaml.safe_load(TASKS.read_text())
        cls.task = {}
        for key in (DB, TABLE, QUERY, WRITE, WHY):
            found = [t for t in tasks if key in t.get("name", "")]
            assert len(found) == 1, f"one task named with {key!r}, found {len(found)}"
            cls.task[key] = found[0]
        cls.order = [t.get("name", "") for t in tasks]
        cls.env = env()

    def run_tasks(self, db, table):
        """The registered results and the WHY message, as Ansible would make them,
        for a site whose database check printed `db` and table check `table`
        (None: the table check did not run)."""
        ctx = {"spock_mesh_peer_provenance_at_peers": {"results": [
            {"stdout": "t", "item": {"inventory_hostname": "zagros-a"}}]}}
        ctx["spock_mesh_peer_provenance_events_db"] = {"stdout": db, "changed": False}
        ctx["spock_mesh_peer_provenance_events_table"] = (
            SKIPPED if not self.ok(self.task[TABLE], ctx) else {"stdout": table, "changed": False})
        ctx["spock_mesh_peer_provenance_events"] = (
            {"stdout": "[]", "changed": False} if self.ok(self.task[QUERY], ctx) else SKIPPED)
        write = self.ok(self.task[WRITE], ctx)
        why = None
        if self.ok(self.task[WHY], ctx):
            why = self.env.from_string(self.task[WHY]["ansible.builtin.debug"]["msg"]).render(**ctx)
        return ctx, write, why

    def ok(self, task, ctx):
        return all(bool(self.env.compile_expression(str(c))(**ctx)) for c in when(task))

    def test_the_table_is_checked_after_the_database_and_before_the_query(self):
        self.assertLess(self.order.index(self.task[DB]["name"]), self.order.index(self.task[TABLE]["name"]))
        self.assertLess(self.order.index(self.task[TABLE]["name"]), self.order.index(self.task[QUERY]["name"]))

    def test_the_table_check_reads_netbird_events_with_to_regclass(self):
        argv = self.task[TABLE]["ansible.builtin.command"]["argv"]
        self.assertEqual(argv[argv.index("-d") + 1], "netbird_events")
        self.assertIn("pg_catalog.to_regclass('public.events')", argv[-1])
        self.assertIs(self.task[TABLE].get("changed_when"), False)

    def test_database_and_table_the_backfill_runs(self):
        ctx, write, why = self.run_tasks("t", "t")
        self.assertFalse(self.env.tests["skipped"](ctx["spock_mesh_peer_provenance_events"]))
        self.assertTrue(write)
        self.assertIsNone(why)

    def test_database_without_table_the_query_does_not_run_and_says_why(self):
        ctx, write, why = self.run_tasks("t", "f")
        self.assertTrue(self.env.tests["skipped"](ctx["spock_mesh_peer_provenance_events"]))
        self.assertFalse(write)
        self.assertIn("has not made its events table", why)
        self.assertNotIn("This site has no netbird_events", why)

    def test_no_database_the_table_is_not_checked_and_the_message_says_so(self):
        ctx, write, why = self.run_tasks("f", None)
        self.assertTrue(self.env.tests["skipped"](ctx["spock_mesh_peer_provenance_events_table"]))
        self.assertTrue(self.env.tests["skipped"](ctx["spock_mesh_peer_provenance_events"]))
        self.assertFalse(write)
        self.assertIn("This site has no netbird_events", why)
        self.assertNotIn("events table", why)


if __name__ == "__main__":
    unittest.main()
