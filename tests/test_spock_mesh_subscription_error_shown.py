"""A local-side Spock subscription that cannot be created says why.

The task that creates it carries the replicator's password in its argv, so it
runs under no_log, and a failure printed only "censored due to no_log". A run
then had to read the founder's Postgres log to learn that its publisher host
did not resolve. The task now registers its result and does not fail itself; the
task after it fails for each subscription that was not created, naming the
peer, its publisher host and psql's own error with the password masked.
"""
import pathlib
import unittest

import jinja2
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
TASKS = ROOT / "ops/ansible/roles/spock-mesh-peering/tasks/per-database.yml"
CREATE = "local-side: ensure subscription pulling FROM each peer"


class SubscriptionErrorShown(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tasks = yaml.safe_load(TASKS.read_text())
        names = [t.get("name", "") for t in cls.tasks]
        cls.i = next(i for i, n in enumerate(names) if CREATE in n)

    def test_the_create_task_registers_and_leaves_the_failure_to_the_next(self):
        t = self.tasks[self.i]
        self.assertTrue(t.get("no_log"), "the argv carries the replicator password")
        self.assertEqual(t.get("register"), "spock_mesh_local_subs")
        self.assertIs(t.get("failed_when"), False)

    def test_the_next_task_fails_with_the_error_and_no_password(self):
        t = self.tasks[self.i + 1]
        self.assertNotIn("no_log", t)
        self.assertEqual(t.get("loop"), "{{ spock_mesh_local_subs.results }}")
        msg = t["ansible.builtin.fail"]["msg"]
        env = jinja2.Environment(undefined=jinja2.StrictUndefined)
        env.filters["default"] = lambda v, d="", *_: d if v is None else v
        env.filters["trim"] = lambda v: str(v).strip()
        item = {"rc": 1, "item": {"node_name": "alpha_netbird", "site_id": "alpha", "publisher_host": "netbird.alpha.lan"},
                "stderr": 'ERROR:  could not connect to the postgresql server: could not translate host name "netbird.alpha.lan" to address\n'
                          "DETAIL:  dsn was: host=netbird.alpha.lan password=s3cret-value"}
        out = env.from_string(msg).render(item=item, spock_mesh_local_node_name="beta_netbird",
                                         spock_mesh_replicator_password="s3cret-value", spock_db={"name": "netbird"})
        self.assertIn("could not translate host name", out)
        self.assertIn("netbird.alpha.lan", out)
        self.assertIn("sub_alpha_netbird_to_beta_netbird", out)
        self.assertNotIn("s3cret-value", out)
        self.assertEqual(t.get("when"), "item.rc | default(0) != 0")


if __name__ == "__main__":
    unittest.main()
