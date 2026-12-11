# SPDX-License-Identifier: Apache-2.0
"""The monitor shows inbound feeds (ADR 1327): goat-ingress writes its document beside the sender's.

An inbound feed is healthy when it is receiving; /api/v1/health answers 503 naming one that is
waiting for input or failing to publish. /api/v1/modifications shows it unchanged. The page draws
its own card for it, with every string as text.
"""
import copy
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
sys.path.insert(0, HERE)
import bn_monitor  # noqa: E402

MARK = '<img src=x onerror="alert(1)">'
SLOT = "00112233445566778899aabbccddeeff"


def _free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def _inbound(state):
    doc = copy.deepcopy(bn_monitor._INBOUND_STATUS_EXAMPLE)
    doc["now"] = time.time()
    doc["feeds"][0]["state"] = state
    return doc


def _outbound():
    return dict(copy.deepcopy(bn_monitor._STATUS_EXAMPLE[0]), now=time.time())


class InboundHealth(unittest.TestCase):
    def test_a_receiving_inbound_feed_is_healthy(self):
        self.assertEqual(bn_monitor.problems([_outbound(), _inbound("receiving")]), [])

    def test_an_inbound_feed_that_is_not_receiving_is_named(self):
        for state in ("waiting-for-input", "publish-error", "stopped"):
            self.assertEqual(bn_monitor.problems([_inbound(state)]), [f"boundary-host-a/console:{state}"])

    def test_an_inbound_feed_is_never_healthy_as_sending(self):
        self.assertEqual(bn_monitor.problems([_inbound("sending")]), ["boundary-host-a/console:sending"])

    def test_outbound_feeds_keep_their_states(self):
        out = _outbound()
        self.assertEqual(bn_monitor.problems([out]), [])
        out["feeds"][0]["state"] = "receiver-refusing"
        self.assertEqual(bn_monitor.problems([out]), ["boundary-host-a/tpq53:receiver-refusing"])


class ReceiverView(unittest.TestCase):
    """The outside system's view (bn-monitor-receiver, --receiver-view) carries no slot and no Zenoh key."""

    def test_an_inbound_feed_loses_its_slot_and_key(self):
        doc = bn_monitor.for_receiver(_inbound("receiving"))
        f = doc["feeds"][0]
        self.assertNotIn("slot", f)
        self.assertNotIn("key", f)
        self.assertEqual(f["totals"]["published"], 7228, "the counts stay")

    def test_a_fabric_feed_loses_its_key(self):
        out = _outbound()
        out["feeds"][0]["fabric"] = {"key": "release/test/radar-a/asterix/048/raw/v1", "categories": [48]}
        f = bn_monitor.for_receiver(out)["feeds"][0]
        self.assertEqual(f["fabric"], {"categories": [48]})

    def test_no_key_or_slot_anywhere_in_what_the_receiver_reads(self):
        d = tempfile.mkdtemp()
        try:
            out = _outbound()
            out["feeds"][0]["fabric"] = {"key": "release/test/radar-a/asterix/048/raw/v1", "categories": [48]}
            for name, doc in (("simple-bn.json", out), ("ingress.json", _inbound("receiving"))):
                with open(os.path.join(d, name), "w") as fh:
                    json.dump(doc, fh)
            port = _free_port()
            proc = subprocess.Popen([sys.executable, os.path.join(os.path.dirname(HERE), "bn_monitor.py"), "--bind",
                                     "127.0.0.1", "--port", str(port), "--status-dir", d, "--receiver-view"])
            try:
                bodies = []
                for path in ("/api/v1/status", "/api/v1/feeds/console", "/api/v1/modifications"):
                    for _ in range(50):
                        try:
                            with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=1) as r:
                                bodies.append(r.read().decode())
                            break
                        except OSError:
                            time.sleep(0.1)
                self.assertEqual(len(bodies), 3)
                for b in bodies:
                    self.assertNotIn(SLOT, b)
                    self.assertNotIn("/stream/asterix/", b)
                    self.assertNotIn("release/test/", b)
            finally:
                proc.terminate()
                proc.wait()
        finally:
            shutil.rmtree(d, ignore_errors=True)


class InboundApi(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.mkdtemp()
        cls.write("simple-bn.json", _outbound())
        cls.write("ingress.json", _inbound("receiving"))
        cls.port = _free_port()
        cls.proc = subprocess.Popen([sys.executable, os.path.join(os.path.dirname(HERE), "bn_monitor.py"),
                                     "--bind", "127.0.0.1", "--port", str(cls.port), "--status-dir", cls.dir])
        for _ in range(50):
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{cls.port}/healthz", timeout=1):
                    break
            except OSError:
                time.sleep(0.1)

    @classmethod
    def tearDownClass(cls):
        cls.proc.terminate()
        cls.proc.wait()
        shutil.rmtree(cls.dir, ignore_errors=True)

    @classmethod
    def write(cls, name, doc):
        with open(os.path.join(cls.dir, name), "w") as f:
            json.dump(doc, f)

    def get(self, path):
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{self.port}{path}", timeout=3) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as e:
            with e:
                return e.code, json.loads(e.read())

    def test_health_follows_the_inbound_feed(self):
        self.write("ingress.json", _inbound("receiving"))
        self.assertEqual(self.get("/api/v1/health"), (200, {"ok": True, "problems": []}))
        self.write("ingress.json", _inbound("waiting-for-input"))
        code, body = self.get("/api/v1/health")
        self.assertEqual(code, 503)
        self.assertEqual(body["problems"], ["boundary-host-a/console:waiting-for-input"])
        self.write("ingress.json", _inbound("receiving"))

    def test_modifications_show_the_inbound_feed_unchanged(self):
        code, rows = self.get("/api/v1/modifications")
        self.assertEqual(code, 200)
        row = [r for r in rows if r["feed"] == "console"][0]
        self.assertIs(row["unchanged"], True)
        self.assertEqual(row["state"], "receiving")

    def test_one_inbound_feed_by_name(self):
        code, f = self.get("/api/v1/feeds/console")
        self.assertEqual(code, 200)
        self.assertEqual(f["direction"], "inbound")
        self.assertEqual(f["slot"], SLOT, "the mesh view keeps the slot for the platform admins")
        self.assertEqual(f["totals"]["rate_dropped"], 0)


@unittest.skipUnless(shutil.which("node"), "node not installed")
class InboundCard(unittest.TestCase):
    def render(self, docs):
        from test_monitor_page import MonitorPage
        return MonitorPage.render(self, docs)

    def test_the_inbound_card_shows_its_counts(self):
        got = self.render([_outbound(), _inbound("receiving")])
        html = got["html"]
        self.assertIn("TPQ-53 (notional)", html)
        self.assertIn("inbound · port 30048", html)
        for label in ("Wrong sender", "Wrong format", "Over rate", "Publish failed"):
            self.assertIn(label, html)
        self.assertIn("s-receiving", html)

    def test_every_inbound_string_is_text(self):
        doc = _inbound("receiving")
        f = doc["feeds"][0]
        for k in ("title", "state", "last_error"):
            f[k] = MARK
        f["port"] = f["sac"] = f["sic"] = MARK
        f["categories"] = [MARK]
        f["rate"] = {"datagrams_per_s": MARK, "bytes_per_s": MARK}
        html = self.render([doc])["html"]
        self.assertNotIn("<img", html.lower())
        self.assertGreaterEqual(html.count("&lt;img"), 8)


if __name__ == "__main__":
    unittest.main()
