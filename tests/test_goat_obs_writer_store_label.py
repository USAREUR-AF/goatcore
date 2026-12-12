#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""The shared Prometheus config labels the audit writer by store only on a
site that opted in to RustFS (ADR 1222).

rules/object-store.yml pages ObjectStoreProbeMissing (critical) for a writer
target with a `store` label and no probe series. A site that never opted in
runs no probe, so its writer target must carry no `store` label, as before
the RustFS work.
"""
import pathlib
import unittest

import jinja2
import yaml

ROOT = pathlib.Path(__file__).resolve().parent.parent
TEMPLATE = ROOT / "ops/compose/goat-obs/prometheus/prometheus.yml"


def writer_labels(**site):
    env = jinja2.Environment(undefined=jinja2.ChainableUndefined)
    env.filters["bool"] = lambda v: str(v).strip().lower() in ("true", "1", "yes", "on")
    rendered = yaml.safe_load(env.from_string(TEMPLATE.read_text(encoding="utf-8")).render(**site))
    job = next(j for j in rendered["scrape_configs"] if j["job_name"] == "audit-subscriber")
    return [(c["targets"][0], (c.get("labels") or {}).get("store")) for c in job["static_configs"]]


class WriterStoreLabel(unittest.TestCase):
    def test_a_site_that_never_opted_in_has_no_store_label(self):
        self.assertEqual(writer_labels(), [("audit-subscriber:9303", None)])

    def test_an_opted_in_site_labels_its_writer_minio_until_the_move(self):
        self.assertEqual(writer_labels(rustfs_enabled=True), [("audit-subscriber:9303", "minio")])

    def test_stage_2_adds_the_second_writer_as_rustfs(self):
        self.assertEqual(
            writer_labels(rustfs_enabled=True, audit_subscriber_second_writer_target="audit-subscriber-rustfs:9303"),
            [("audit-subscriber:9303", "minio"), ("audit-subscriber-rustfs:9303", "rustfs")])

    def test_after_the_move_the_writer_reads_rustfs(self):
        self.assertEqual(writer_labels(rustfs_enabled=True, audit_subscriber_object_store="rustfs"),
                         [("audit-subscriber:9303", "rustfs")])

    def test_a_selector_alone_also_labels(self):
        self.assertEqual(writer_labels(audit_subscriber_object_store="rustfs"), [("audit-subscriber:9303", "rustfs")])


if __name__ == "__main__":
    unittest.main()
