#!/usr/bin/env python3
"""Tests for object_store_cutover: the judgements rustfs-cutover.yml and
minio-retire.yml make on what they measured on a host (ADR 1222).

Each test gives a filter fixed inputs and checks the decision. The cases are
the ones that cost data if the play gets them wrong: two quotas that do not fit
on one disk, a bucket whose retention differs, an object stored unlocked, a
comparison that says PASS with events missing, a soak with a failed day in it.

    python3 tests/ansible_filter_plugins/test_object_store_cutover.py
"""

import importlib.util
import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FILTERS = ROOT / "ops" / "ansible" / "filter_plugins"
spec = importlib.util.spec_from_file_location("object_store_cutover", FILTERS / "object_store_cutover.py")
osc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(osc)

GIB = 1024 ** 3

METRICS = """\
# HELP goat_audit_batches_uploaded_total batches stored
# TYPE goat_audit_batches_uploaded_total counter
goat_audit_batches_uploaded_total 41
goat_audit_write_errors_total{kind="put"} 1
goat_audit_write_errors_total{kind="tail"} 2
goat_audit_drop_total 0
goat_audit_samples_total{vendor="a"} 900
"""

LIFECYCLE = json.dumps({"Rules": [
    {"ID": "audit-integrity-zombie-delete-markers", "Status": "Enabled", "Filter": {"Prefix": ""},
     "Expiration": {"ExpiredObjectDeleteMarker": True}},
    {"ID": "audit-integrity-three-tier", "Status": "Enabled", "Filter": {"Prefix": ""},
     "Expiration": {"Days": 30}, "NoncurrentVersionExpiration": {"NoncurrentDays": 1},
     "AbortIncompleteMultipartUpload": {"DaysAfterInitiation": 1}},
]})


def raw(retention="Object locking 'GOVERNANCE' is configured for 30DAYS.", versioning="local/audit-integrity versioning is enabled",
        lifecycle=LIFECYCLE, quota="Bucket `local/audit-integrity` has hard quota of 60 GiB"):
    return {"retention": retention, "versioning": versioning, "lifecycle": lifecycle, "quota": quota}


def facts(avail, minio_used, minio_quota, rustfs_used, rustfs_quota, total=1000 * GIB, minio_logical=0):
    return {"fs_total_bytes": total, "fs_avail_bytes": avail, "stores": {
        "minio": {"used_bytes": minio_used, "logical_bytes": minio_logical, "quota_bytes": minio_quota},
        "rustfs": {"used_bytes": rustfs_used, "quota_bytes": rustfs_quota}}}


class Counters(unittest.TestCase):
    def test_sums_label_sets_and_reads_all_three(self):
        self.assertEqual(osc.audit_writer_counters(METRICS), {"uploaded": 41, "write_errors": 3, "drops": 0})

    def test_a_missing_counter_is_none_not_zero(self):
        got = osc.audit_writer_counters("goat_audit_drop_total 0\n")
        self.assertIsNone(got["uploaded"])
        self.assertEqual(got["drops"], 0)

    def test_empty_text_reads_nothing(self):
        self.assertEqual(osc.audit_writer_counters(""), {"uploaded": None, "write_errors": None, "drops": None})


class DiskBudget(unittest.TestCase):
    def test_two_quotas_that_do_not_fit_are_refused_with_the_shortfall(self):
        # 500 GiB free, MinIO may add 120, RustFS may add 420: 40 GiB short of the 150 GiB line.
        got = osc.object_store_disk_budget(facts(500 * GIB, 300 * GIB, [420 * GIB], 0, [420 * GIB]), 0.15, 1.0)
        self.assertFalse(got["ok"])
        self.assertEqual(got["avail_after_bytes"], -40 * GIB)
        self.assertIn("short by %d bytes" % (190 * GIB), got["problems"][0])

    def test_a_lower_target_quota_fits(self):
        got = osc.object_store_disk_budget(facts(500 * GIB, 300 * GIB, [420 * GIB], 0, [200 * GIB]), 0.15, 1.0)
        self.assertTrue(got["ok"], got)
        self.assertEqual(got["may_add_bytes"], 320 * GIB)
        self.assertEqual(got["line_bytes"], 150 * GIB)

    def test_exactly_on_the_line_passes_and_one_byte_under_fails(self):
        self.assertTrue(osc.object_store_disk_budget(facts(470 * GIB, 300 * GIB, [420 * GIB], 0, [200 * GIB]), 0.15, 1.0)["ok"])
        self.assertFalse(osc.object_store_disk_budget(facts(470 * GIB - 1, 300 * GIB, [420 * GIB], 0, [200 * GIB]), 0.15, 1.0)["ok"])

    def test_a_bucket_with_no_quota_is_refused(self):
        got = osc.object_store_disk_budget(facts(900 * GIB, 1 * GIB, [8 * GIB, None], 0, [8 * GIB]), 0.15, 1.0)
        self.assertFalse(got["ok"])
        self.assertIn("minio has a bucket with no quota", got["problems"][0])

    def test_the_measured_on_disk_ratio_is_used_when_it_is_above_the_floor(self):
        # MinIO holds 110 GiB on disk for 100 GiB logical: its 200 GiB quota can take 220 GiB of disk.
        got = osc.object_store_disk_budget(facts(900 * GIB, 110 * GIB, [200 * GIB], 0, [10 * GIB], minio_logical=100 * GIB), 0.15, 1.05)
        self.assertEqual(got["stores"]["minio"]["ondisk_ratio"], 1.1)
        self.assertEqual(got["stores"]["minio"]["may_add_bytes"], 110 * GIB)
        self.assertEqual(got["stores"]["rustfs"]["ondisk_ratio"], 1.05)

    def test_missing_facts_are_a_refusal(self):
        self.assertFalse(osc.object_store_disk_budget({"fs_total_bytes": 1}, 0.15)["ok"])


class BucketSettings(unittest.TestCase):
    def test_reads_the_four_settings(self):
        got = osc.object_store_bucket_settings(raw())
        self.assertTrue(got["ok"], got)
        self.assertEqual((got["lock_mode"], got["lock_days"], got["versioning"], got["quota_bytes"]),
                         ("GOVERNANCE", 30, "enabled", 60 * GIB))
        self.assertEqual([r["id"] for r in got["lifecycle_rules"]],
                         ["audit-integrity-three-tier", "audit-integrity-zombie-delete-markers"])

    def test_an_error_line_is_not_a_setting(self):
        got = osc.object_store_bucket_settings(raw(retention="mc: <ERROR> Unable to get object lock configuration. Access Denied.",
                                                   lifecycle="", quota="mc: <ERROR> quota"))
        self.assertFalse(got["ok"])
        self.assertEqual(len(got["problems"]), 3)

    def test_an_empty_lifecycle_export_is_a_problem(self):
        self.assertIn("lifecycle", " ".join(osc.object_store_bucket_settings(raw(lifecycle=""))["problems"]))

    def test_json_forms_are_read_too(self):
        got = osc.object_store_bucket_settings(raw(
            retention='{"op":"info","mode":"GOVERNANCE","validity":"30DAYS","status":"success"}',
            versioning='{"status":"success","versioning":{"status":"Enabled"}}',
            quota='{"status":"success","quota":%d,"type":"hard"}' % (8 * GIB)))
        self.assertTrue(got["ok"], got)
        self.assertEqual((got["lock_days"], got["quota_bytes"]), (30, 8 * GIB))

    def test_suspended_versioning_is_not_enabled(self):
        self.assertEqual(osc.object_store_bucket_settings(raw(versioning="versioning is suspended"))["versioning"], "not-enabled")


class SettingsDiff(unittest.TestCase):
    def both(self, **target_changes):
        source = osc.object_store_bucket_settings(raw(quota="hard quota of 100 GiB"))
        target = osc.object_store_bucket_settings(raw(**target_changes))
        return osc.object_store_settings_diff(source, target, "GOVERNANCE", 30, 100, 60)

    def test_equal_protection_passes(self):
        self.assertTrue(self.both()["ok"], self.both())

    def test_a_shorter_target_retention_is_refused(self):
        got = self.both(retention="Object locking 'GOVERNANCE' is configured for 7DAYS.")
        self.assertFalse(got["ok"])
        self.assertIn("target default retention is GOVERNANCE 7 days", " ".join(got["problems"]))

    def test_a_missing_lifecycle_rule_is_refused_by_parsing_rules_not_counting_lines(self):
        one_rule = json.dumps({"Rules": [json.loads(LIFECYCLE)["Rules"][1]]})
        # The text still holds "ID" twice in total with the source; only parsing sees one rule.
        self.assertIn("lifecycle rules differ", " ".join(self.both(lifecycle=one_rule)["problems"]))

    def test_a_quota_the_server_does_not_enforce_as_declared_is_refused(self):
        source = osc.object_store_bucket_settings(raw(quota="hard quota of 420 GiB"))
        target = osc.object_store_bucket_settings(raw())
        got = osc.object_store_settings_diff(source, target, "GOVERNANCE", 30, 520, 60)
        self.assertIn("source enforces a quota of %d bytes, and the site declares 520 GiB" % (420 * GIB), got["problems"])

    def test_a_target_quota_above_the_source_is_refused(self):
        source = osc.object_store_bucket_settings(raw(quota="hard quota of 50 GiB"))
        got = osc.object_store_settings_diff(source, osc.object_store_bucket_settings(raw()), "GOVERNANCE", 30, 50, 60)
        self.assertIn("larger than the source quota", " ".join(got["problems"]))

    def test_an_undeclared_quota_is_refused(self):
        source = osc.object_store_bucket_settings(raw())
        self.assertFalse(osc.object_store_settings_diff(source, source, "GOVERNANCE", 30, 60, None)["ok"])


class RetentionGate(unittest.TestCase):
    WRITTEN = "2026-12-04T21:47:57.747294717Z"

    def test_thirty_days_governance_passes(self):
        got = osc.object_store_retention_gate('{"mode":"GOVERNANCE","until":"2027-01-03T21:47:57.747294717Z","status":"success"}',
                                              self.WRITTEN, 30, 60)
        self.assertTrue(got["ok"], got)
        self.assertEqual(got["locked_days"], 30.0)

    def test_an_object_with_no_lock_is_refused(self):
        got = osc.object_store_retention_gate('{"status":"success","mode":"","until":""}', self.WRITTEN, 30, 60)
        self.assertFalse(got["ok"])

    def test_a_shorter_lock_is_refused(self):
        got = osc.object_store_retention_gate('{"mode":"GOVERNANCE","retainUntilDate":"2026-12-11T21:47:57Z"}', self.WRITTEN, 30, 60)
        self.assertIn("expected 30 days", " ".join(got["problems"]))

    def test_compliance_is_not_governance(self):
        got = osc.object_store_retention_gate('{"mode":"COMPLIANCE","until":"2027-01-03T21:47:57Z"}', self.WRITTEN, 30, 60)
        self.assertIn("locked COMPLIANCE", " ".join(got["problems"]))

    def test_an_error_text_is_refused(self):
        self.assertFalse(osc.object_store_retention_gate("mc: <ERROR> Access Denied.", self.WRITTEN)["ok"])


def day(n, status="PASS", missing=0, source=1000, target=1000):
    return {"since": "2026-12-%02dT00:00:00Z" % n, "until": "2026-12-%02dT00:00:00Z" % (n + 1),
            "status": status, "missing_in_target": missing, "source_events": source, "target_events": target}


class CompareVerdict(unittest.TestCase):
    # The overlap starts at the first full hour after the first RustFS object.
    # The fixtures use whole UTC days, so the overlap starts at a midnight.
    START = "2026-12-06T00:00:00Z"

    def test_seven_clean_days_pass(self):
        got = osc.object_store_compare_verdict([day(n) for n in range(6, 13)], self.START, 7)
        self.assertTrue(got["ok"], got)

    def test_a_pass_with_fewer_target_events_is_a_failure(self):
        reports = [day(n) for n in range(6, 13)]
        reports[3] = day(9, target=999)
        got = osc.object_store_compare_verdict(reports, self.START, 7)
        self.assertFalse(got["ok"])
        self.assertIn("counts 999 target events against 1000 source events", " ".join(got["problems"]))

    def test_six_days_are_not_seven(self):
        got = osc.object_store_compare_verdict([day(n) for n in range(6, 12)], self.START, 7)
        self.assertEqual((got["ok"], got["clean_days"]), (False, 6))

    def test_a_gap_between_windows_is_refused(self):
        got = osc.object_store_compare_verdict([day(n) for n in (6, 7, 8, 10, 11, 12, 13)], self.START, 7)
        self.assertIn("does not follow the window before it", " ".join(got["problems"]))

    def test_a_first_window_after_the_overlap_start_is_refused(self):
        # Review of 626adcda5: days 10 to 16 passed for an overlap that began on
        # day 6, so days 6 to 9 were never compared.
        got = osc.object_store_compare_verdict([day(n) for n in range(10, 17)], self.START, 7)
        self.assertFalse(got["ok"])
        self.assertIn("not at the start of the overlap", " ".join(got["problems"]))

    def test_an_overlap_that_starts_mid_day_needs_a_window_from_that_hour(self):
        start = "2026-12-05T13:00:00Z"
        late = osc.object_store_compare_verdict([day(n) for n in range(6, 13)], start, 7)
        self.assertIn("not at the start of the overlap", " ".join(late["problems"]))
        first = {"since": start, "until": "2026-12-06T13:00:00Z", "status": "PASS",
                 "missing_in_target": 0, "source_events": 1000, "target_events": 1000}
        self.assertTrue(osc.object_store_compare_verdict([first], start, 1)["ok"])

    def test_old_reports_are_refused_when_a_maximum_age_is_given(self):
        # Review of 626adcda5: reports ending weeks before the handover passed.
        reports = [day(n) for n in range(6, 13)]
        stale = osc.object_store_compare_verdict(reports, self.START, 7, "2026-12-20T00:00:00Z", 93600)
        self.assertFalse(stale["ok"])
        self.assertIn("were not compared", " ".join(stale["problems"]))
        fresh = osc.object_store_compare_verdict(reports, self.START, 7, "2026-12-13T20:00:00Z", 93600)
        self.assertTrue(fresh["ok"], fresh)
        self.assertEqual(fresh["compared_until"], "2026-12-13T00:00:00+00:00")
        self.assertEqual(fresh["compared_until_epoch"], 1797120000)

    def test_a_window_before_the_overlap_is_refused(self):
        got = osc.object_store_compare_verdict([day(n) for n in range(5, 12)], self.START, 7)
        self.assertIn("starts before the overlap began", " ".join(got["problems"]))

    def test_an_empty_source_window_is_refused(self):
        got = osc.object_store_compare_verdict([day(6, source=0, target=0)], self.START, 1)
        self.assertIn("empty source window", " ".join(got["problems"]))

    def test_no_reports_is_refused(self):
        self.assertFalse(osc.object_store_compare_verdict([], self.START, 7)["ok"])

    def test_a_window_that_has_not_ended_is_refused(self):
        # Found in the lab run of 2026-12-05: a report for a day still in the future passed.
        got = osc.object_store_compare_verdict([day(6)], self.START, 1, "2026-12-06T12:00:00Z")
        self.assertFalse(got["ok"])
        self.assertIn("ends after the current time", " ".join(got["problems"]))
        self.assertTrue(osc.object_store_compare_verdict([day(6)], self.START, 1, "2026-12-07T00:00:00Z")["ok"])

    def test_an_unreadable_current_time_is_refused(self):
        self.assertFalse(osc.object_store_compare_verdict([day(6)], self.START, 1, "soon")["ok"])


def soak(days, bad=()):
    return [{"day": "2026-12-%02d" % d, "clean": d not in bad, "problems": [] if d not in bad else ["x"]} for d in days]


class SoakVerdict(unittest.TestCase):
    def test_seven_clean_days_pass(self):
        got = osc.object_store_soak_verdict(soak(range(6, 13)), "2026-12-12T09:00:00Z", 7, "2026-12-05T14:00:00Z")
        self.assertTrue(got["ok"], got)
        self.assertEqual(got["clean_days"], 7)

    def test_a_failed_day_restarts_the_count(self):
        got = osc.object_store_soak_verdict(soak(range(6, 13), bad=(9,)), "2026-12-12T09:00:00Z", 7)
        self.assertEqual((got["ok"], got["clean_days"]), (False, 3))

    def test_a_day_with_no_row_restarts_the_count(self):
        got = osc.object_store_soak_verdict(soak([6, 7, 8, 10, 11, 12]), "2026-12-12T09:00:00Z", 7)
        self.assertEqual(got["clean_days"], 3)

    def test_a_stale_newest_row_is_refused(self):
        got = osc.object_store_soak_verdict(soak(range(6, 13)), "2026-12-20T09:00:00Z", 7)
        self.assertIn("more than one day old", " ".join(got["problems"]))

    def test_days_before_the_soak_started_do_not_count(self):
        got = osc.object_store_soak_verdict(soak(range(1, 13)), "2026-12-12T09:00:00Z", 7, "2026-12-08T00:00:00Z")
        self.assertEqual((got["ok"], got["clean_days"]), (False, 5))

    def test_a_later_row_for_one_day_replaces_the_earlier_one(self):
        rows = soak(range(6, 13)) + [{"day": "2026-12-12", "clean": False, "problems": ["write errors rose"]}]
        self.assertFalse(osc.object_store_soak_verdict(rows, "2026-12-12T23:00:00Z", 7)["ok"])

    def test_no_rows_is_refused(self):
        self.assertFalse(osc.object_store_soak_verdict([], "2026-12-12T09:00:00Z")["ok"])


class QuotaAndSize(unittest.TestCase):
    def test_quota_text_and_json(self):
        self.assertEqual(osc.object_store_quota_bytes("Bucket `local/b` has hard quota of 1.0 GiB"), GIB)
        self.assertEqual(osc.object_store_quota_bytes('{"status":"success","quota":%d}' % (4 * GIB)), 4 * GIB)

    def test_no_quota_and_an_error_read_as_none(self):
        self.assertIsNone(osc.object_store_quota_bytes("Bucket `local/b` has no quota"))
        self.assertIsNone(osc.object_store_quota_bytes(""))

    def test_du_sums_the_reported_size(self):
        self.assertEqual(osc.object_store_du_bytes('{"prefix":"b","size":15277454,"objects":3,"status":"success"}'), 15277454)
        self.assertEqual(osc.object_store_du_bytes("mc: <ERROR> Access Denied"), 0)


class ParseTime(unittest.TestCase):
    # mc prints lastModified with trailing zeros dropped, so a fraction can have
    # any length from 1 to 9 digits. Python 3.10 (an Ubuntu 22.04 controller)
    # rejects every length but 3 and 6 unless the parser pads it.
    def test_every_fraction_length_parses_to_the_same_instant(self):
        expected = osc._parse_time("2026-12-05T10:00:00.500000Z")
        self.assertIsNotNone(expected)
        for frac in ("5", "50", "500", "5000", "50000", "500000", "500000000"):
            with self.subTest(frac=frac):
                self.assertEqual(osc._parse_time("2026-12-05T10:00:00.%sZ" % frac), expected)

    def test_no_fraction_and_a_numeric_offset_still_parse(self):
        self.assertEqual(osc._parse_time("2026-12-05T11:00:00+0100"),
                         osc._parse_time("2026-12-05T10:00:00Z"))

    def test_garbage_is_none(self):
        self.assertIsNone(osc._parse_time("not a time"))


class NewestObject(unittest.TestCase):
    def test_picks_the_newest_row_and_ignores_errors(self):
        text = "\n".join([
            '{"status":"success","type":"file","lastModified":"2026-12-05T10:00:00Z","size":10,"key":"site-A/a.ndjson"}',
            '{"status":"success","type":"file","lastModified":"2026-12-05T10:01:00.5Z","size":11,"key":"site-A/b.ndjson"}',
            '{"status":"error","error":{"message":"x"}}',
        ])
        got = osc.object_store_newest_object(text)
        self.assertEqual((got["key"], got["size"]), ("site-A/b.ndjson", 11))

    def test_an_empty_listing_is_empty(self):
        self.assertEqual(osc.object_store_newest_object(""), {})


# -- Recovery: the drill gate, the rollback text, the journal, the return ---------

DRILL = {"drill_goatnet": "dev", "goatnet": "dev", "date": "2026-12-05", "recovery_time_seconds": 240,
         "audit_events_lost": 0, "verdict": "pass"}


def drill(**changes):
    record = dict(DRILL)
    for key, value in changes.items():
        if value is None:
            record.pop(key)
        else:
            record[key] = value
    return json.dumps(record)


class DrillGate(unittest.TestCase):
    def test_a_complete_record_passes_on_any_goatnet(self):
        got = osc.object_store_drill_gate(drill(), False, "prod", "/overlay/record.json")
        self.assertEqual((got["ok"], got["mode"]), (True, "record"))
        self.assertIn("recovery 240 s, audit events lost 0", got["note"])

    def test_no_record_is_refused(self):
        for text in ("", None, "not json", "[1, 2]"):
            got = osc.object_store_drill_gate(text, False, "prod", "/overlay/record.json")
            self.assertFalse(got["ok"])
            self.assertIn("no drill record at /overlay/record.json", got["problems"][0])

    def test_each_missing_field_is_refused_and_named(self):
        for field in ("goatnet", "date", "recovery_time_seconds", "audit_events_lost", "verdict"):
            got = osc.object_store_drill_gate(drill(**{field: None}), False, "prod", "/r.json")
            self.assertFalse(got["ok"], field)
            self.assertIn(field, got["problems"][0])

    def test_a_field_of_the_wrong_kind_is_refused(self):
        for field, value in (("recovery_time_seconds", "240"), ("audit_events_lost", True), ("audit_events_lost", 1.5), ("goatnet", "")):
            self.assertFalse(osc.object_store_drill_gate(drill(**{field: value}), False, "prod")["ok"], (field, value))

    def test_a_failed_drill_and_an_unmeasured_recovery_are_refused(self):
        self.assertIn("not 'pass'", osc.object_store_drill_gate(drill(verdict="fail"), False, "prod")["problems"][0])
        self.assertIn("above 0", osc.object_store_drill_gate(drill(recovery_time_seconds=0), False, "prod")["problems"][0])

    def test_events_lost_in_the_drill_do_not_refuse_but_are_in_the_note(self):
        got = osc.object_store_drill_gate(drill(audit_events_lost=7), False, "prod")
        self.assertTrue(got["ok"])
        self.assertIn("audit events lost 7", got["note"])

    def test_a_record_for_another_goatnet_than_its_drill_goatnet_is_refused(self):
        self.assertFalse(osc.object_store_drill_gate(drill(goatnet="prod"), False, "prod")["ok"])

    def test_the_drill_flag_passes_only_on_the_named_drill_goatnet(self):
        named = json.dumps({"drill_goatnet": "dev"})
        self.assertEqual(osc.object_store_drill_gate(named, True, "dev")["mode"], "drill")
        for goatnet in ("prod", ""):
            got = osc.object_store_drill_gate(named, True, goatnet, "/r.json")
            self.assertFalse(got["ok"])
            self.assertIn("runs only on the drill goatnet ('dev')", got["problems"][0])

    def test_the_drill_flag_with_no_named_drill_goatnet_is_refused_and_says_what_to_write(self):
        for text in ("", None, "{}", json.dumps({"drill_goatnet": ""})):
            got = osc.object_store_drill_gate(text, True, "dev", "/r.json")
            self.assertFalse(got["ok"])
            self.assertIn('commit that file to the deployment overlay with the one line {"drill_goatnet": "dev"}', got["problems"][0])
        self.assertIn("does not exist", osc.object_store_drill_gate("", True, "dev", "/r.json")["problems"][0])
        self.assertIn("names none", osc.object_store_drill_gate("{}", True, "dev", "/r.json")["problems"][0])

    def test_a_record_that_only_names_the_drill_goatnet_does_not_pass_without_the_flag(self):
        self.assertFalse(osc.object_store_drill_gate(json.dumps({"drill_goatnet": "dev"}), False, "dev")["ok"])


def at(stages=None, **more):
    return dict({"site_id": "site-a", "stages": stages or {}}, **more)


class RollbackText(unittest.TestCase):
    CMD = "play.sh rustfs-cutover.yml -e target=site_hosts"

    def say(self, record, retired=False):
        return osc.object_store_cutover_rollback(record, self.CMD, "site-a", retired, "/data/minio")

    def test_nothing_begun_needs_no_rollback(self):
        for record in ({}, None, at(), at(consumers={"portal_audit": "minio"})):
            got = self.say(record)
            self.assertEqual((got["kind"], got["position"]), ("none", "not-started"))
            self.assertTrue(got["text"].startswith("none needed"))

    def test_stages_2_to_4_name_the_rollback_command(self):
        for record in (at({"second-writer": {"started_at": "t"}}),
                       at({"second-writer": {"completed_at": "t"}, "overlap": {"completed_at": "t"}, "readers": {}}),
                       at(consumers={"audit_fifo_evict": "rustfs"})):
            got = self.say(record)
            self.assertEqual(got["kind"], "rollback")
            self.assertTrue(got["text"].startswith(self.CMD + " --tags rollback"))

    def test_a_stage_5_that_began_names_the_return(self):
        got = self.say(at({"second-writer": {"completed_at": "t"}, "stop-first-writer": {"started_at": "t"}}))
        self.assertEqual((got["kind"], got["position"]), ("return", "handover-open"))
        self.assertIn(self.CMD + " --tags return", got["text"])
        self.assertNotIn("point of no return is passed", got["text"])

    def test_a_recorded_gap_names_the_return_even_with_stage_5_not_begun(self):
        got = self.say(at({"second-writer": {"completed_at": "t"}}, minio_gaps=[{"from": "a", "until": "b"}]))
        self.assertEqual(got["kind"], "return")

    def test_after_stage_5_the_text_says_point_of_no_return_and_names_the_flag(self):
        got = self.say(at({"stop-first-writer": {"completed_at": "t", "handover_boundary": "t"}, "consolidate": {"completed_at": "t"}}))
        self.assertEqual((got["kind"], got["position"]), ("return", "past-point-of-no-return"))
        self.assertIn("The point of no return is passed", got["text"])
        self.assertIn("-e rustfs_cutover_return_accept_rustfs_only_events=site-a", got["text"])
        self.assertIn("deletes nothing", got["text"])

    def test_after_the_retirement_there_is_none(self):
        got = self.say(at({"stop-first-writer": {"completed_at": "t"}}), retired=True)
        self.assertEqual(got["kind"], "restore")
        self.assertIn("/data/minio", got["text"])
        self.assertNotIn("--tags return ", got["text"].replace("--tags return refuses", ""))

    def test_after_a_rollback_or_a_return_the_site_is_at_the_start(self):
        self.assertEqual(self.say(at(rollbacks=[{}], returns=[{}], consumers={"portal_audit": "minio"}))["kind"], "none")


JOURNAL = "\n".join("\t".join(row) for row in [
    ("2026-12-05T10:00:00Z", "preflight", "start", ""),
    ("2026-12-05T10:00:30Z", "preflight", "ok", "drill record /r.json"),
    ("2026-12-05T10:01:00Z", "stop-first-writer", "start", ""),
    ("2026-12-05T10:05:00Z", "stop-first-writer", "stopped", "the second writer stores a new object: no | rollback: return"),
    ("2026-12-05T10:06:00Z", "return", "start", ""),
    ("2026-12-05T10:09:20Z", "return", "ok", "200 s"),
    ("2026-12-05T10:20:00Z", "second-writer", "start", ""),
]) + "\n"


class Journal(unittest.TestCase):
    def test_recovery_time_is_read_from_the_two_lines_of_the_return(self):
        got = osc.object_store_journal_summary(JOURNAL, {})
        self.assertEqual(got["rows"], 7)
        self.assertEqual(got["recoveries"], [{"entry": "return", "started": "2026-12-05T10:06:00Z", "ended": "2026-12-05T10:09:20Z",
                                              "seconds": 200, "after_stop_at": "2026-12-05T10:05:00Z",
                                              "after_stop_of": "stop-first-writer", "since_stop_seconds": 260}])

    def test_a_start_with_no_end_is_an_interrupted_run(self):
        got = osc.object_store_journal_summary(JOURNAL, {})
        self.assertEqual(got["interrupted"], [{"stage": "second-writer", "started": "2026-12-05T10:20:00Z"}])
        self.assertEqual(got["last_stop"]["stage"], "stop-first-writer")

    def test_a_stop_that_a_later_stage_end_followed_is_not_counted_from(self):
        text = "\n".join("\t".join(r) for r in [
            ("2026-12-05T10:00:00Z", "preflight", "start", ""), ("2026-12-05T10:00:05Z", "preflight", "stopped", "no drill record"),
            ("2026-12-05T10:01:00Z", "preflight", "start", ""), ("2026-12-05T10:01:30Z", "preflight", "ok", ""),
            ("2026-12-05T10:02:00Z", "second-writer", "start", ""),
            ("2026-12-05T10:04:00Z", "rollback", "start", ""), ("2026-12-05T10:04:11Z", "rollback", "ok", "")])
        got = osc.object_store_journal_summary(text, {})
        self.assertEqual(got["recoveries"], [{"entry": "rollback", "started": "2026-12-05T10:04:00Z", "ended": "2026-12-05T10:04:11Z", "seconds": 11,
                                              "after_interrupted_stage": "second-writer", "after_interrupted_start": "2026-12-05T10:02:00Z",
                                              "since_interrupted_start_seconds": 131}])
        self.assertEqual(got["interrupted"], [], "the rollback closed the interrupted stage")
        self.assertEqual(got["last_stop"]["stage"], "preflight")

    def test_a_stage_run_again_closes_its_earlier_start(self):
        text = JOURNAL + "2026-12-05T10:21:00Z\tsecond-writer\tstart\t\n2026-12-05T10:23:00Z\tsecond-writer\tok\t\n"
        self.assertEqual(osc.object_store_journal_summary(text, {})["interrupted"], [])

    def test_the_state_names_the_point_of_no_return(self):
        record = at({"second-writer": {"completed_at": "t"}, "stop-first-writer": {"completed_at": "t2", "handover_boundary": "t1"}},
                    consumers={"audit_subscriber": "rustfs"})
        state = "\n".join(osc.object_store_journal_summary("", record)["state"])
        self.assertIn("point of no return (stage 5): passed at t1", state)
        self.assertIn("position: past-point-of-no-return", state)
        self.assertIn("not passed", "\n".join(osc.object_store_journal_summary("", at())["state"]))

    def test_an_empty_or_broken_journal_is_empty(self):
        for text in ("", None, "no tabs here\n", "not-a-time\tx\tok\t\n"):
            self.assertEqual(osc.object_store_journal_summary(text, {})["rows"], 0)


class FailedHandover(unittest.TestCase):
    RECORD = {"site_id": "site-a", "consumers": {"portal_audit": "rustfs"},
              "stages": {"second-writer": {"completed_at": "t", "first_writer_baseline": {"started_at": "old", "restarts": 0, "counters": {"drops": 0}}},
                         "overlap": {"completed_at": "t"}, "readers": {"completed_at": "t"},
                         "stop-first-writer": {"started_at": "2026-12-05T10:00:00Z", "started_epoch": 100, "confirmed_for_site": "site-a"}}}
    STOP = {"started_at": "2026-12-05T10:00:05Z", "started_epoch": 105, "exit_code": 0}
    FIRST = {"status": "running", "started_at": "new", "restarts": 0, "counters": {"uploaded": None, "write_errors": None, "drops": None}}

    def after(self):
        return osc.object_store_failed_handover(self.RECORD, "2026-12-05T10:03:43Z", self.STOP, self.FIRST, {"status": "running"})

    def test_stage_5_has_not_begun_so_it_can_run_again(self):
        got = self.after()
        self.assertNotIn("stop-first-writer", got["stages"])
        self.assertEqual(sorted(got["stages"]), ["overlap", "readers", "second-writer"])
        self.assertIn("stop-first-writer", self.RECORD["stages"], "the record given is not changed")

    def test_the_attempt_and_the_time_minio_had_no_writer_are_kept(self):
        got = self.after()
        self.assertEqual(got["minio_gaps"], [{"from": "2026-12-05T10:00:05Z", "until": "2026-12-05T10:03:43Z", "cause": "stage 5 handover failed"}])
        attempt = got["failed_handovers"][0]
        self.assertEqual((attempt["first_writer_down"]["seconds"], attempt["confirmed_for_site"], attempt["first_writer_restarted"]), (218, "site-a", True))
        self.assertEqual(attempt["first_writer_baseline_before"]["started_at"], "old")

    def test_the_baseline_is_the_first_writer_after_its_restart(self):
        self.assertEqual(self.after()["stages"]["second-writer"]["first_writer_baseline"]["started_at"], "new")

    def test_a_second_failure_adds_a_second_entry(self):
        once = self.after()
        once["stages"]["stop-first-writer"] = {"started_at": "2026-12-05T11:00:00Z"}
        twice = osc.object_store_failed_handover(once, "2026-12-05T11:04:00Z", {"started_at": "2026-12-05T11:00:02Z"}, self.FIRST, {})
        self.assertEqual((len(twice["failed_handovers"]), len(twice["minio_gaps"])), (2, 2))

    def test_the_rollback_text_after_it_is_the_return(self):
        self.assertEqual(osc.object_store_cutover_rollback(self.after(), "cmd", "site-a")["kind"], "return")


class ReturnWindow(unittest.TestCase):
    def test_after_stage_5_it_is_the_handover_boundary(self):
        got = osc.object_store_return_window(at({"stop-first-writer": {"completed_at": "x", "handover_boundary": "2026-12-05T10:00:00Z", "started_at": "2026-12-05T09:59:00Z"}}))
        self.assertEqual((got["ok"], got["since"], got["since_epoch"]), (True, "2026-12-05T10:00:00Z", 1796464800))

    def test_an_earlier_gap_moves_it_back(self):
        got = osc.object_store_return_window(at({"stop-first-writer": {"handover_boundary": "2026-12-05T10:00:00Z"}},
                                                minio_gaps=[{"from": "2026-12-05T08:00:00Z", "until": "2026-12-05T08:03:00Z"}]))
        self.assertEqual(got["since"], "2026-12-05T08:00:00Z")
        self.assertIn("MinIO had no writer", got["reason"])

    def test_a_stage_5_that_did_not_finish_counts_from_its_start(self):
        got = osc.object_store_return_window(at({"stop-first-writer": {"started_at": "2026-12-05T10:00:00Z"}}))
        self.assertEqual(got["since"], "2026-12-05T10:00:00Z")

    def test_an_interrupted_return_keeps_its_window(self):
        got = osc.object_store_return_window(at({}, return_in_progress={"since": "2026-12-05T07:00:00Z"}))
        self.assertEqual(got["since"], "2026-12-05T07:00:00Z")

    def test_no_time_in_the_record_is_refused(self):
        for record in ({}, at({"second-writer": {"completed_at": "t"}})):
            self.assertFalse(osc.object_store_return_window(record)["ok"])


class ReturnUntil(unittest.TestCase):
    # A stage 5 handover failed: MinIO had no writer from 10:00:05 to 10:03:43.
    GAP = {"minio_gaps": [{"from": "2026-12-05T10:00:05Z", "until": "2026-12-05T10:03:43Z", "cause": "stage 5 handover failed"}]}
    GAP_END = 1796465023  # 2026-12-05T10:03:43Z

    def test_soon_after_the_gap_it_reaches_one_margin_past_its_end_and_waits(self):
        # The return starts 84 s after the gap ended, as in the lab run that lost 573 events.
        got = osc.object_store_return_until(self.GAP, self.GAP_END + 84, 190, "minio")
        self.assertEqual((got["until_epoch"], got["wait_until_epoch"], got["gap_end"]),
                         (self.GAP_END + 190, self.GAP_END + 380, "2026-12-05T10:03:43Z"))
        self.assertIn("MinIO had no writer until 2026-12-05T10:03:43Z", got["reason"])

    def test_long_after_the_gap_it_ends_one_margin_before_the_start_and_does_not_wait(self):
        got = osc.object_store_return_until(self.GAP, self.GAP_END + 3600, 190, "minio")
        self.assertEqual((got["until_epoch"], got["wait_until_epoch"]), (self.GAP_END + 3600 - 190, 0))

    def test_the_newest_of_several_gaps_counts(self):
        record = {"minio_gaps": self.GAP["minio_gaps"] + [{"from": "2026-12-05T11:00:00Z", "until": "2026-12-05T11:02:00Z"}]}
        got = osc.object_store_return_until(record, self.GAP_END + 3600 + 60, 190, "minio")
        self.assertEqual(got["gap_end"], "2026-12-05T11:02:00Z")

    def test_a_main_writer_started_after_the_window_is_an_end_too(self):
        # Stage 5 began and the main writer was started again by hand: no gap end is recorded.
        record = {"stages": {"stop-first-writer": {"started_at": "2026-12-05T10:00:00Z"}}}
        got = osc.object_store_return_until(record, self.GAP_END + 30, 190, "minio", False, "2026-12-05T10:03:43.123456789Z")
        self.assertEqual((got["until_epoch"], got["gap_end"]), (self.GAP_END + 190, "2026-12-05T10:03:43Z"))

    def test_a_main_writer_started_before_the_window_is_not(self):
        record = {"stages": {"stop-first-writer": {"started_at": "2026-12-05T10:00:00Z"}}}
        got = osc.object_store_return_until(record, self.GAP_END + 30, 190, "minio", False, "2026-12-04T09:00:00Z")
        self.assertEqual((got["until_epoch"], got["wait_until_epoch"]), (self.GAP_END + 30 - 190, 0))

    def test_with_no_writer_on_minio_every_object_counts(self):
        for main, first in (("rustfs", False), ("stopped", False), ("minio", True), ("minio", "true")):
            got = osc.object_store_return_until(self.GAP, self.GAP_END + 84, 190, main, first)
            self.assertEqual((got["until_epoch"], got["wait_until_epoch"]), ("", 0), (main, first))


class ReturnVerdict(unittest.TestCase):
    DIFF = {"ok": True, "only_events": 12000, "only_objects": 20, "only_bytes": 8 * 1024 ** 2, "since": "2026-12-05T10:00:00Z", "problems": []}

    def test_events_only_on_rustfs_are_refused_and_counted(self):
        got = osc.object_store_return_verdict(self.DIFF, False, 25 * GIB, GIB)
        self.assertFalse(got["ok"])
        self.assertIn("RustFS holds 12000 audit event(s) that MinIO lacks, in 20 object(s)", got["problems"][0])

    def test_the_acceptance_lets_it_go_on_with_a_copy(self):
        got = osc.object_store_return_verdict(self.DIFF, True, 25 * GIB, GIB)
        self.assertEqual((got["ok"], got["needs_copy"], got["only_events"]), (True, True, 12000))

    def test_no_events_needs_no_acceptance_and_no_copy(self):
        got = osc.object_store_return_verdict(dict(self.DIFF, only_events=0, only_objects=0, only_bytes=0), False, None, 0)
        self.assertEqual((got["ok"], got["needs_copy"]), (True, False))

    def test_a_copy_that_does_not_fit_under_the_quota_is_refused(self):
        got = osc.object_store_return_verdict(self.DIFF, True, GIB, GIB - 1024)
        self.assertFalse(got["ok"])
        self.assertIn("does not fit", got["problems"][0])

    def test_an_unread_quota_is_refused_when_a_copy_is_needed(self):
        self.assertFalse(osc.object_store_return_verdict(self.DIFF, True, None, 0)["ok"])

    def test_a_comparison_that_failed_is_refused_even_with_the_acceptance(self):
        for diff in (None, {}, {"ok": False, "problems": ["mc ls exited 1"], "only_events": None}, {"ok": True, "only_events": None}):
            got = osc.object_store_return_verdict(diff, True, 25 * GIB, 0)
            self.assertFalse(got["ok"])
            self.assertIn("could not be compared", got["problems"][0])


if __name__ == "__main__":
    unittest.main()
