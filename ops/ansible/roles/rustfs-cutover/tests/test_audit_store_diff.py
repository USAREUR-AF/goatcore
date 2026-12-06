#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Tests for files/audit_store_diff.py, the comparison of two object stores by
audit event that the return to MinIO and a second attempt at stage 5 decide on.

The script runs against the stand-in host of the stage tests: the stub `docker`
answers `mc ls`, `mc cat` and `mc cp` from world.json. No container and no store.

    python3 ops/ansible/roles/rustfs-cutover/tests/test_audit_store_diff.py
"""
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE.parent / "files" / "audit_store_diff.py"
STUB_DOCKER = HERE / "stubs" / "bin" / "docker"
spec = importlib.util.spec_from_file_location("audit_store_diff", SCRIPT)
diff = importlib.util.module_from_spec(spec)
spec.loader.exec_module(diff)


def body(name, count, writer, late_ms=0, payload=None):
    """`count` events as one writer stores them: the same events, its own
    event_id, and its own receive time (`late_ms` after the other writer's)."""
    return "".join(json.dumps({"event_id": "%s/%s#%d" % (writer, name, i), "key_expr": "fixture/seq",
                               "ts": "2026-12-05T10:00:%02d.%03dZ" % (i * 5, late_ms),
                               "payload_hash": payload or "sha256:%s-%d" % (name, i)}) + "\n"
                   for i in range(count))


class StoreDiff(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        for name in ("minio", "rustfs", "second", "spool"):
            (self.root / name).mkdir()
        self.env = dict(os.environ, STUB_WORLD=str(self.root), AUDIT_STORE_DIFF_DOCKER=str(STUB_DOCKER), PYTHONDONTWRITEBYTECODE="1")
        init = {"minio_endpoint": "https://minio.fixture.test:9000", "rustfs_endpoint": "https://rustfs.fixture.test:9010",
                "rustfs_image": "r", "writer_image": "w", "portal_image": "p", "minio_compose_dir": str(self.root / "minio"),
                "rustfs_compose_dir": str(self.root / "rustfs"), "minio_data_root": str(self.root / "minio-data"),
                "second_container": "audit-subscriber-rustfs", "second_compose_dir": str(self.root / "second"), "prefix": "fixture-A"}
        subprocess.run([sys.executable, str(HERE / "stubs" / "world.py"), "init", json.dumps(init)], env=self.env, check=True)
        self.now = time.time()

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, store, key, age, text):
        world = json.loads((self.root / "world.json").read_text())
        world["stores"][store].setdefault("objects", {})[key] = {"mtime": self.now - age, "body": text}
        (self.root / "world.json").write_text(json.dumps(world))

    def objects(self, store):
        return json.loads((self.root / "world.json").read_text())["stores"][store].get("objects", {})

    def run_diff(self, *extra, subject="rustfs", since=600):
        other = "minio" if subject == "rustfs" else "rustfs"
        done = subprocess.run([sys.executable, str(SCRIPT), "--subject-dir", str(self.root / subject), "--against-dir", str(self.root / other),
                               "--bucket", "audit-integrity", "--prefix", "fixture-A", "--since", str(int(self.now - since)), "--margin", "190"]
                              + list(extra), env=self.env, capture_output=True, text=True)
        return done.returncode, json.loads(done.stdout.strip().splitlines()[-1])

    def test_the_same_events_under_other_keys_are_not_missing(self):
        self.put("rustfs", "2026/12/05/10/1-a.ndjson", 100, body("a", 5, "second"))
        self.put("minio", "2026/12/05/10/2-a.ndjson", 130, body("a", 5, "first"))
        rc, got = self.run_diff()
        self.assertEqual((rc, got["ok"], got["only_events"], got["subject_events"] >= 5), (0, True, 0, True))

    def test_events_only_the_subject_holds_are_counted(self):
        self.put("rustfs", "2026/12/05/10/1-a.ndjson", 100, body("a", 5, "second"))
        self.put("rustfs", "2026/12/05/10/4-b.ndjson", 80, body("b", 2, "second"))
        rc, got = self.run_diff()
        self.assertEqual((rc, got["only_events"], got["only_objects"]), (0, 7, 2))

    def test_a_receive_time_that_differs_by_milliseconds_is_the_same_event(self):
        # Lab run, 2026-12-05: 7 in 100 events differed by 1 or 2 ms between the writers.
        self.put("rustfs", "2026/12/05/10/1-a.ndjson", 100, body("a", 5, "second", late_ms=2))
        self.put("minio", "2026/12/05/10/2-a.ndjson", 130, body("a", 5, "first"))
        self.assertEqual(self.run_diff()[1]["only_events"], 0)
        self.assertEqual(self.run_diff(subject="minio")[1]["only_events"], 0)

    def test_the_same_payload_five_seconds_later_is_another_event(self):
        self.put("rustfs", "2026/12/05/10/1-a.ndjson", 100, body("a", 3, "second", payload="sha256:same"))
        self.put("minio", "2026/12/05/10/2-a.ndjson", 130, body("a", 2, "first", payload="sha256:same"))
        self.assertEqual(self.run_diff()[1]["only_events"], 1)

    def test_one_event_on_the_other_store_pairs_with_one_event_only(self):
        # The subject holds the five events twice (two writers stored them). The other store holds them once.
        self.put("rustfs", "2026/12/05/10/1-a.ndjson", 100, body("a", 5, "second"))
        self.put("rustfs", "2026/12/05/10/3-a.ndjson", 90, body("a", 5, "main", late_ms=1))
        self.put("minio", "2026/12/05/10/2-a.ndjson", 95, body("a", 5, "first"))
        self.assertEqual(self.run_diff()[1]["only_events"], 5)

    def test_an_object_the_other_store_stored_far_earlier_does_not_match(self):
        self.put("rustfs", "2026/12/05/10/1-a.ndjson", 100, body("a", 3, "second"))
        self.put("minio", "2026/12/05/09/2-a.ndjson", 100 + 400, body("a", 3, "first"))   # outside the margin
        self.assertEqual(self.run_diff()[1]["only_events"], 3)

    def test_until_leaves_out_the_newest_objects(self):
        self.put("rustfs", "2026/12/05/10/1-a.ndjson", 100, body("a", 3, "second"))
        self.put("rustfs", "2026/12/05/10/9-z.ndjson", 5, body("z", 4, "second"))
        rc, got = self.run_diff("--until", str(int(self.now - 30)))
        self.assertEqual((got["only_events"], got["subject_objects"]), (3, 1))

    def test_the_other_direction(self):
        self.put("minio", "2026/12/05/10/2-m.ndjson", 100, body("m", 6, "first"))
        rc, got = self.run_diff(subject="minio")
        self.assertEqual((rc, got["only_events"]), (0, 6))

    def test_copy_writes_the_object_reads_it_back_and_lists_it(self):
        text = body("b", 4, "second")
        self.put("rustfs", "2026/12/05/10/4-b.ndjson", 80, text)
        listing = self.root / "copied.tsv"
        rc, got = self.run_diff("--copy", "--spool", str(self.root / "spool"), "--list-out", str(listing))
        self.assertEqual((rc, got["ok"], got["only_events"], got["copied"]["copied_objects"], got["copied"]["verified_objects"]),
                         (0, True, 4, 1, 1))
        self.assertEqual(self.objects("minio")["2026/12/05/10/4-b.ndjson"]["body"], text)
        self.assertEqual(len(self.objects("rustfs")), 1, "the source object is still on the subject store")
        key, size, digest, events = listing.read_text().strip().split("\t")
        self.assertEqual((key, int(size), int(events), len(digest)), ("2026/12/05/10/4-b.ndjson", len(text), 4, 64))
        self.assertEqual(os.listdir(self.root / "spool"), [], "the spool is left empty")
        # A second run finds the copy by its key and bytes: nothing to count, nothing copied twice.
        rc, again = self.run_diff("--copy", "--spool", str(self.root / "spool"), "--list-out", str(listing))
        self.assertEqual((rc, again["only_events"], again["same_key_objects"] - got["same_key_objects"], again["copied"]["copied_objects"]), (0, 0, 1, 0))
        self.assertEqual(len(listing.read_text().splitlines()), 1)

    def test_a_key_the_other_store_holds_with_other_bytes_is_never_overwritten(self):
        self.put("rustfs", "2026/12/05/10/4-b.ndjson", 80, body("b", 4, "second"))
        self.put("minio", "2026/12/05/10/4-b.ndjson", 80, body("other", 1, "first"))
        before = self.objects("minio")["2026/12/05/10/4-b.ndjson"]["body"]
        rc, got = self.run_diff("--copy", "--spool", str(self.root / "spool"))
        self.assertEqual((rc, got["ok"], got["copied"]["copied_objects"]), (1, False, 0))
        self.assertIn("not overwritten", " ".join(got["problems"]))
        self.assertEqual(self.objects("minio")["2026/12/05/10/4-b.ndjson"]["body"], before)

    def test_a_store_that_cannot_be_listed_is_a_failure_with_no_count(self):
        done = subprocess.run([sys.executable, str(SCRIPT), "--subject-dir", str(self.root / "spool"), "--against-dir", str(self.root / "minio"),
                               "--bucket", "audit-integrity", "--prefix", "fixture-A", "--since", "0"], env=self.env, capture_output=True, text=True)
        got = json.loads(done.stdout.strip().splitlines()[-1])
        self.assertEqual((done.returncode, got["ok"], got["only_events"]), (1, False, None))

    def test_the_script_never_asks_a_store_to_delete(self):
        text = SCRIPT.read_text()
        for word in ('"rm"', '"rb"', "--force", "--remove", '"mirror"', "--overwrite"):
            self.assertNotIn(word, text)


class Times(unittest.TestCase):
    def test_the_forms_mc_prints(self):
        self.assertEqual(diff.parse_time("2026-12-05T09:52:04.802Z"), 1796464324.802)
        self.assertEqual(diff.parse_time("2026-12-05T09:51:04Z"), 1796464264.0)
        self.assertAlmostEqual(diff.parse_time("2027-01-04T09:51:04.792760956Z"), 1799056264.79276, places=4)
        self.assertEqual(diff.parse_time("2026-12-05T10:51:04+01:00"), 1796464264.0)
        self.assertIsNone(diff.parse_time("yesterday"))


class EventIds(unittest.TestCase):
    def test_the_object_key_in_event_id_does_not_make_two_events(self):
        one = diff.events(body("a", 3, "first").encode())
        two = diff.events(body("a", 3, "second", late_ms=1).encode())
        self.assertEqual([mark for mark, _ in one], [mark for mark, _ in two])
        self.assertEqual(len(set(mark for mark, _ in one)), 3)
        self.assertAlmostEqual(two[0][1] - one[0][1], 0.001, places=4)

    def test_a_line_that_is_not_json_still_counts(self):
        self.assertEqual(len(diff.events(b"not json\n\n{\"a\": 1}\n")), 2)

    def test_a_time_that_cannot_be_read_must_be_equal(self):
        one = diff.events(b'{"event_id": "a", "ts": "t0", "k": 1}\n')[0]
        two = diff.events(b'{"event_id": "b", "ts": "t1", "k": 1}\n')[0]
        self.assertNotEqual(one[0], two[0])
        self.assertIsNone(one[1])


if __name__ == "__main__":
    unittest.main()
