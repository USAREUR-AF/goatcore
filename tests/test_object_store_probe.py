#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Run the object store probe against a fake client and check what it writes.

The rows the fake returns are the ones the pinned mc client printed against
MinIO and RustFS 1.0.6 in the lab. The checks here are the ones a rule depends
on: a failed read leaves the value out instead of writing a 0, the series set
is the same for both stores, the probe never writes to the store, and no
credential or provider text is written.
"""
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    "probe", ROOT / "ops/ansible/roles/object-store-probe/files/probe.py")
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)

LIFECYCLE = {"status": "success", "config": {"Rules": [
    {"ID": "a", "Status": "Enabled", "Expiration": {"Days": 30}},
    {"ID": "b", "Status": "Enabled", "Expiration": {"ExpiredObjectDeleteMarker": True}},
    {"ID": "c", "Status": "Disabled", "Expiration": {"Days": 1}}]}}


class FakeMC:
    """Answers by the first words of the command. `fail` maps a command
    prefix to the CommandError to raise."""

    def __init__(self, fail=None, quota=1073741824, retention=("GOVERNANCE", "30DAYS"),
                 lifecycle=LIFECYCLE, versions=None):
        self.fail, self.quota, self.retention = fail or {}, quota, retention
        self.lifecycle, self.versions = lifecycle, versions or []
        self.count, self.commands = 0, []

    def _check(self, args):
        self.count += 1
        self.commands.append(args[0])
        for prefix, error in self.fail.items():
            if " ".join(args).startswith(prefix):
                raise error

    def run(self, *args, as_json=True, timeout=None, limit=0):
        self._check(args)
        if args[0] == "quota":
            row = {"status": "success", "bucket": "b"}
            if self.quota:
                row.update(quota=self.quota, type="hard")
            return [row]
        if args[0] == "retention":
            if self.retention is None:
                raise probe.CommandError("other")
            return [{"op": "info", "enabled": "Enabled", "mode": self.retention[0],
                     "validity": self.retention[1], "status": "success"}]
        if args[0] == "stat":
            return [{"status": "success", "ObjectLock": {"enabled": "", "mode": "", "validity": ""}}]
        if args[0] == "ilm":
            if self.lifecycle is None:
                raise probe.CommandError("other", "NoSuchLifecycleConfiguration")
            return [self.lifecycle]
        if args[0] == "du":
            return [{"status": "success", "objects": 1, "size": 2}]
        return []

    def stream(self, *args, timeout):
        self._check(args)
        yield from self.versions


class ProbeTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        base = Path(self.tmp.name)
        (base / "textfile").mkdir()
        (base / "state").mkdir()
        self.config = {
            "store": "rustfs", "alias": "probe", "env_file": str(base / "x.env"), "ca_path": "/ca.crt",
            "mc_image": "example.test/mc@sha256:" + "0" * 64, "textfile_dir": str(base / "textfile"),
            "state_dir": str(base / "state"), "network": "host", "container_prefix": "goat-s3-probe",
            "command_timeout": 20, "usage_timeout": 300, "usage_interval_seconds": 3600,
            "buckets": [{"name": "audit-integrity", "expect_quota": True, "expect_retention_mode": "governance",
                         "expect_retention_days": 30, "expect_lifecycle": True, "measure_usage": True}]}
        probe.validate(self.config)

    def core(self, mc, store="rustfs"):
        config = dict(self.config, store=store)
        series = probe.Series(store)
        ok, _ = probe.core_pass(config, mc, 1000, series)
        return self.flat(series), ok

    def usage(self, mc, now, measure=True):
        series = probe.Series("rustfs")
        ok = probe.usage_pass(self.config, mc, now, series, measure)
        return self.flat(series), ok

    @staticmethod
    def flat(series):
        out = {}
        for lines in series.values.values():
            for line in lines:
                key, value = line.rsplit(" ", 1)
                out[key] = float(value)
        return out

    def test_healthy_pass_writes_every_series(self):
        got, ok = self.core(FakeMC())
        self.assertTrue(ok)
        self.assertEqual(got['goat_s3_up{store="rustfs"}'], 1)
        self.assertEqual(got['goat_s3_bucket_quota_bytes{bucket="audit-integrity",store="rustfs"}'], 1073741824)
        self.assertEqual(got['goat_s3_bucket_quota_configured{bucket="audit-integrity",store="rustfs"}'], 1)
        self.assertEqual(got['goat_s3_bucket_default_retention_days{bucket="audit-integrity",store="rustfs"}'], 30)
        self.assertEqual(got['goat_s3_bucket_default_retention_mode{bucket="audit-integrity",mode="governance",store="rustfs"}'], 1)
        # Enabled rules only: the Disabled one is not counted.
        self.assertEqual(got['goat_s3_bucket_lifecycle_rules{bucket="audit-integrity",store="rustfs"}'], 2)
        self.assertEqual(got['goat_s3_probe_last_success_timestamp_seconds{store="rustfs"}'], 1000)

    def test_the_probe_only_reads(self):
        mc = FakeMC(versions=[{"status": "success", "type": "file", "key": "a", "size": 1}])
        self.core(mc)
        self.usage(mc, 1000)
        self.assertEqual(sorted(set(mc.commands)), ["du", "ilm", "ls", "quota", "retention"])
        # No mc verb that writes appears as a command in the engine.
        source = (ROOT / "ops/ansible/roles/object-store-probe/files/probe.py").read_text()
        for verb in ("cp", "pipe", "mb", "put", "mirror", "mv", "admin", "rb"):
            self.assertNotIn('mc.run("%s"' % verb, source, msg=verb)
            self.assertNotIn('mc.stream("%s"' % verb, source, msg=verb)
        self.assertNotIn('mc.run("rm"', source)

    def test_series_set_is_identical_for_both_stores_apart_from_the_label(self):
        names = []
        for store in ("minio", "rustfs"):
            got, _ = self.core(FakeMC(), store)
            names.append(sorted(key.replace('store="%s"' % store, 'store="S"') for key in got))
        self.assertEqual(names[0], names[1])

    def test_unreachable_store_reports_down_with_a_reason_and_skips_the_checks(self):
        mc = FakeMC(fail={"ls": probe.CommandError("tls")})
        got, ok = self.core(mc)
        self.assertFalse(ok)
        self.assertEqual(mc.count, 1)  # one timeout, not one per check
        self.assertEqual(got['goat_s3_up{store="rustfs"}'], 0)
        self.assertEqual(got['goat_s3_probe_failure{reason="tls",store="rustfs"}'], 1)
        self.assertEqual(got['goat_s3_probe_failure{reason="auth",store="rustfs"}'], 0)
        self.assertEqual(got['goat_s3_probe_check_success{bucket="audit-integrity",check="quota",store="rustfs"}'], 0)
        self.assertNotIn('goat_s3_bucket_quota_bytes{bucket="audit-integrity",store="rustfs"}', got)
        self.assertEqual(got['goat_s3_probe_last_run_timestamp_seconds{store="rustfs"}'], 1000)
        self.assertEqual(got['goat_s3_probe_last_success_timestamp_seconds{store="rustfs"}'], 0)

    def test_a_setting_that_cannot_be_read_is_left_out_never_written_as_zero(self):
        got, ok = self.core(FakeMC(fail={"quota": probe.CommandError("auth", "AccessDenied")}))
        self.assertFalse(ok)
        self.assertEqual(got['goat_s3_probe_check_success{bucket="audit-integrity",check="quota",store="rustfs"}'], 0)
        self.assertNotIn('goat_s3_bucket_quota_configured{bucket="audit-integrity",store="rustfs"}', got)
        self.assertNotIn('goat_s3_bucket_quota_bytes{bucket="audit-integrity",store="rustfs"}', got)
        # The other settings were read and are still written.
        self.assertEqual(got['goat_s3_bucket_lifecycle_rules{bucket="audit-integrity",store="rustfs"}'], 2)

    def test_missing_settings_are_measured_as_missing(self):
        got, ok = self.core(FakeMC(quota=0, retention=("", "0"), lifecycle=None))
        self.assertTrue(ok)  # every read worked; the alert rules judge the values
        self.assertEqual(got['goat_s3_bucket_quota_configured{bucket="audit-integrity",store="rustfs"}'], 0)
        self.assertEqual(got['goat_s3_bucket_default_retention_days{bucket="audit-integrity",store="rustfs"}'], 0)
        self.assertEqual(got['goat_s3_bucket_default_retention_mode{bucket="audit-integrity",mode="none",store="rustfs"}'], 1)
        self.assertEqual(got['goat_s3_bucket_lifecycle_rules{bucket="audit-integrity",store="rustfs"}'], 0)
        self.assertEqual(got['goat_s3_bucket_quota_expected{bucket="audit-integrity",store="rustfs"}'], 1)

    def test_bucket_without_object_lock_is_no_retention_not_a_failed_read(self):
        got, ok = self.core(FakeMC(retention=None))
        self.assertTrue(ok)
        self.assertEqual(got['goat_s3_bucket_default_retention_days{bucket="audit-integrity",store="rustfs"}'], 0)

    def test_usage_counts_versions_and_markers_in_any_order(self):
        # RustFS lists the delete marker first and does not group by key.
        rows = [
            {"status": "success", "type": "file", "key": "t/b", "size": 0, "isDeleteMarker": True},
            {"status": "success", "type": "file", "key": "site-a/2026/01/02/03/a.ndjson", "size": 2},
            {"status": "success", "type": "file", "key": "site-a/2026/01/02/03/a.ndjson", "size": 2},
            {"status": "success", "type": "file", "key": "site-a/2026/01/01/23/b.ndjson", "size": 2},
            {"status": "success", "type": "folder", "key": "t/", "size": 0}]
        got, ok = self.usage(FakeMC(versions=rows), 1000)
        self.assertTrue(ok)
        # Hour prefixes of the audit writer's keys: 2026-01-01 23:00 and 2026-01-02 03:00 UTC.
        self.assertEqual(got['goat_s3_bucket_oldest_hour_timestamp_seconds{bucket="audit-integrity",store="rustfs"}'], 1767308400)
        self.assertEqual(got['goat_s3_bucket_newest_hour_timestamp_seconds{bucket="audit-integrity",store="rustfs"}'], 1767322800)
        self.assertEqual(got['goat_s3_bucket_usage_interval_seconds{bucket="audit-integrity",store="rustfs"}'], 3600)
        self.assertEqual(got['goat_s3_bucket_bytes{bucket="audit-integrity",store="rustfs"}'], 6)
        self.assertEqual(got['goat_s3_bucket_versions{bucket="audit-integrity",store="rustfs"}'], 3)
        self.assertEqual(got['goat_s3_bucket_delete_markers{bucket="audit-integrity",store="rustfs"}'], 1)
        self.assertEqual(got['goat_s3_bucket_objects{bucket="audit-integrity",store="rustfs"}'], 1)

    def test_failed_listing_keeps_the_last_values_and_their_age(self):
        rows = [{"status": "success", "type": "file", "key": "a", "size": 5}]
        self.usage(FakeMC(versions=rows), 1000)
        got, ok = self.usage(FakeMC(fail={"ls": probe.CommandError("network")}), 5000)
        self.assertFalse(ok)
        self.assertEqual(got['goat_s3_bucket_usage_success{bucket="audit-integrity",store="rustfs"}'], 0)
        self.assertEqual(got['goat_s3_bucket_bytes{bucket="audit-integrity",store="rustfs"}'], 5)
        self.assertIn('goat_s3_bucket_usage_timestamp_seconds{bucket="audit-integrity",store="rustfs"}', got)

    def test_usage_runs_only_when_due_and_is_restated_every_run(self):
        NOW = 1796465000
        rows = [{"status": "success", "type": "file", "key": "a", "size": 5}]
        self.assertTrue(probe.usage_due(self.config, NOW))
        self.usage(FakeMC(versions=rows), NOW)
        self.assertFalse(probe.usage_due(self.config, NOW + 3599))
        self.assertTrue(probe.usage_due(self.config, NOW + 3600))
        mc = FakeMC()
        got, ok = self.usage(mc, NOW + 60, measure=False)
        self.assertEqual(mc.count, 0)  # no request: the saved values are written again
        self.assertEqual(got['goat_s3_bucket_bytes{bucket="audit-integrity",store="rustfs"}'], 5)

    def test_no_usage_series_before_the_first_listing(self):
        got, ok = self.usage(FakeMC(), 1000, measure=False)
        self.assertNotIn('goat_s3_bucket_bytes{bucket="audit-integrity",store="rustfs"}', got)
        self.assertNotIn('goat_s3_bucket_usage_timestamp_seconds{bucket="audit-integrity",store="rustfs"}', got)

    def test_output_file_is_valid_exposition_and_world_readable(self):
        series = probe.Series("rustfs")
        probe.core_pass(self.config, FakeMC(), 1000, series)
        probe.usage_pass(self.config, FakeMC(versions=[{"status": "success", "type": "file", "key": "a", "size": 5}]), 1000, series, True)
        series.write(self.config["textfile_dir"], "goat_s3_probe_rustfs.prom")
        path = Path(self.config["textfile_dir"]) / "goat_s3_probe_rustfs.prom"
        self.assertEqual(path.stat().st_mode & 0o777, 0o644)
        seen_help = set()
        for line in path.read_text().splitlines():
            if line.startswith("# HELP "):
                name = line.split()[2]
                self.assertNotIn(name, seen_help)
                seen_help.add(name)
            elif not line.startswith("#"):
                self.assertRegex(line, r'^goat_s3_[a-z_]+\{[a-z_]+="[^"]*"(,[a-z_]+="[^"]*")*\} -?[0-9.e+]+$')
                self.assertIn(line.split("{")[0], seen_help)
        self.assertEqual(list(Path(self.config["textfile_dir"]).glob(".goat-s3-*")), [])

    def test_error_text_is_classified_and_never_kept(self):
        self.assertEqual(probe.classify("tls: failed to verify certificate: x509: certificate signed by unknown authority"), "tls")
        self.assertEqual(probe.classify("The Access Key Id you provided does not exist in our records."), "auth")
        self.assertEqual(probe.classify("Insufficient permissions to access this path"), "auth")
        self.assertEqual(probe.classify("dial tcp: lookup store.example.test: no such host"), "network")
        self.assertEqual(probe.classify("Remote bucket does not support locking"), "other")
        with self.assertRaises(probe.CommandError) as caught:
            probe.MC.raise_on_error([{"status": "error", "error": {"message": "x", "cause": {
                "message": "The Access Key Id you provided does not exist", "error": {"Code": "InvalidAccessKeyId"}}}}], 1)
        self.assertEqual((caught.exception.reason, caught.exception.code), ("auth", "InvalidAccessKeyId"))

    def test_client_runs_with_the_site_ca_alone_and_never_insecure(self):
        argv = probe.MC(self.config).argv("name")
        joined = " ".join(argv)
        for needed in ("MC_CONFIG_DIR=/mc-config", "SSL_CERT_FILE=/mc-config/certs/CAs/storage-ca.crt",
                       "SSL_CERT_DIR=/mc-no-system-certs", "--env-file"):
            self.assertIn(needed, joined)
        self.assertNotIn("--insecure", joined)
        self.assertEqual(argv[argv.index("--entrypoint") + 1], "mc")

    def test_configuration_is_refused_before_anything_runs(self):
        for change in ({"store": "Rust FS"}, {"buckets": []}, {"buckets": [{"name": "UPPER"}]}, {"usage_interval_seconds": 5},
                       {"buckets": [{"name": "x1", "expect_retention_mode": "governance", "expect_retention_days": 0}]},
                       {"textfile_dir": "/nonexistent-dir"}):
            with self.assertRaises(probe.Failure):
                probe.validate(dict(self.config, **change))

    def test_retention_validity_parsing(self):
        self.assertEqual(probe.parse_validity("30DAYS"), 30)
        self.assertEqual(probe.parse_validity("1YEARS"), 365)
        self.assertEqual(probe.parse_validity("0"), 0)
        with self.assertRaises(probe.CommandError):
            probe.parse_validity("soon")

    def test_policies_are_read_only(self):
        for store in ("minio", "rustfs"):
            policy = json.loads((ROOT / "ops/minio/policies" / ("s3-probe-%s.json" % store)).read_text())
            actions = [a for s in policy["Statement"] for a in s["Action"]]
            self.assertTrue(all(s["Effect"] == "Allow" for s in policy["Statement"]))
            # Read-only: list and read settings. No object read, write or delete.
            for action in actions:
                self.assertRegex(action, r"^(s3:(List|Get)Bucket[A-Za-z]*|s3:GetLifecycleConfiguration|admin:GetBucketQuota)$")
            self.assertNotIn("s3:GetObject", actions)


if __name__ == "__main__":
    unittest.main(verbosity=2)
