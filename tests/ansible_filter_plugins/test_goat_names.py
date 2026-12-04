#!/usr/bin/env python3
"""The Ansible filter goat_names reproduces every case of ops/naming/vectors.yaml (ADR 1293).

    python3 tests/ansible_filter_plugins/test_goat_names.py
"""

import importlib.util
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("goat_names", ROOT / "ops" / "ansible" / "filter_plugins" / "goat_names.py")
gn = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gn)
VECTORS = yaml.safe_load((ROOT / "ops" / "naming" / "vectors.yaml").read_text())


class Vectors(unittest.TestCase):
    def test_names(self):
        for sid, case in VECTORS["sites"].items():
            got = gn.site_names(case["vars"])
            for k, want in case["names"].items():
                with self.subTest(site=sid, name=k):
                    self.assertEqual(got[k], want)

    def test_nodes(self):
        for sid, case in VECTORS["sites"].items():
            for db, want in (case.get("nodes") or {}).items():
                with self.subTest(site=sid, db=db):
                    self.assertEqual(gn.spock_node(case["vars"], db), want)

    def test_subscriptions(self):
        sites = VECTORS["sites"]
        for c in VECTORS["subscriptions"]:
            with self.subTest(**c):
                got = gn.spock_subscription(sites[c["provider"]]["vars"], sites[c["subscriber"]]["vars"], c["db"])
                self.assertEqual(got, c["name"])

    def test_refused(self):
        for c in VECTORS["refused"]:
            with self.subTest(vars=c["vars"]):
                with self.assertRaises(gn.SiteNameError) as e:
                    gn.site_names(c["vars"])
                self.assertTrue(str(e.exception).startswith(c["because"] + ":"), str(e.exception))

    def test_postgres_budget(self):
        # The longest Postgres name the forms make: a re-seed copy of a subscription
        # between two 12-character places must fit 63 bytes (ADR 1293 §4).
        a = {"goatnet": "abcdefghijklmnop", "site_place": "abcdefghijkl"}
        b = {"goatnet": "abcdefghijklmnop", "site_place": "zbcdefghijkl"}
        self.assertLessEqual(len(gn.spock_subscription(a, b, "kratos") + "_copy"), 63)
        self.assertLessEqual(len(gn.site_names(a)["site_id"]), 63)

    def test_the_reader_without_pyyaml_reads_the_spec_as_pyyaml_does(self):
        text = (ROOT / "ops" / "naming" / "site-names.yaml").read_text()
        self.assertEqual(gn._read_spec(text), yaml.safe_load(text))

    def test_filters_registered(self):
        f = gn.FilterModule().filters()
        self.assertEqual(f["goat_site_names"](VECTORS["sites"]["north"]["vars"])["spock_node"], "north")


if __name__ == "__main__":
    unittest.main()
