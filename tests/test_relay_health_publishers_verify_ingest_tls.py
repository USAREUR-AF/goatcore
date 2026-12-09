#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# test_relay_health_publishers_verify_ingest_tls.py: the relay-health publishers
# send their bearer token only to an ingest whose certificate verifies, over
# https only.
#
# Static: in host-net-publish.sh, zenoh-health-probe.sh, canary-publish.sh and
# goatnet-summary-publish.sh, every curl call that sends an Authorization header
# carries --proto =https and neither -k nor --insecure.
#
# Run: goatnet-summary-publish.sh against a stand-in ingest on 127.0.0.1. With a
# certificate the client does not trust, the stand-in receives no request; with
# its CA trusted (CURL_CA_BUNDLE), it receives the POST and the token; to an
# http:// target, nothing is sent. Skips without curl or openssl, unless
# GOAT_TEST_REQUIRE_CURL=1.

import http.server
import os
import re
import shutil
import ssl
import subprocess
import tempfile
import threading
import unittest

REPO = os.path.normpath(os.path.join(os.path.dirname(__file__), ".."))
HEALTH = os.path.join(REPO, "ops", "relay", "health")
PUBLISHERS = (
    "host-net-publish.sh",
    "zenoh-health-probe.sh",
    "canary-publish.sh",
    "goatnet-summary-publish.sh",
)
TOKEN = "probe-token-0123456789abcdef"


def curl_calls(text):
    """Each curl invocation in a shell script, its continuation lines joined."""
    joined = re.sub(r"\\\n\s*", " ", text)
    return [line for line in joined.splitlines() if re.search(r"\bcurl\s", line)]


class StaticTest(unittest.TestCase):
    def test_bearer_calls_verify_and_need_https(self):
        for name in PUBLISHERS:
            with open(os.path.join(HEALTH, name)) as f:
                calls = [c for c in curl_calls(f.read()) if "Authorization:" in c]
            self.assertTrue(calls, f"{name}: no curl call sends an Authorization header")
            for call in calls:
                flags = call.split("curl", 1)[1]
                self.assertNotRegex(flags, r"(^|\s)-[a-zA-Z]*k[a-zA-Z]*(\s|$)", f"{name}: -k on {call.strip()}")
                self.assertNotIn("--insecure", flags, f"{name}: {call.strip()}")
                self.assertIn("--proto =https", flags, f"{name}: {call.strip()}")


class Recorder(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        self.server.seen.append((self.path, self.headers.get("Authorization"), body))
        self.send_response(204)
        self.end_headers()

    def log_message(self, *args):
        pass


def serve(tls_ctx=None):
    srv = http.server.HTTPServer(("127.0.0.1", 0), Recorder)
    srv.seen = []
    if tls_ctx is not None:
        srv.socket = tls_ctx.wrap_socket(srv.socket, server_side=True)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


class RunTest(unittest.TestCase):
    def setUp(self):
        missing = [t for t in ("curl", "openssl", "bash") if not shutil.which(t)]
        if missing:
            if os.environ.get("GOAT_TEST_REQUIRE_CURL") == "1":
                self.fail(f"GOAT_TEST_REQUIRE_CURL=1 but {missing} not on PATH")
            self.skipTest(f"{missing} required")
        self.tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.tmp)
        t = self.tmp
        for args in (
            ["genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", f"{t}/ca.key"],
            ["req", "-x509", "-new", "-key", f"{t}/ca.key", "-subj", "/CN=probe-ca", "-days", "1",
             "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign",
             "-out", f"{t}/ca.crt"],
            ["genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", f"{t}/srv.key"],
            ["req", "-new", "-key", f"{t}/srv.key", "-subj", "/CN=127.0.0.1", "-out", f"{t}/srv.csr"],
        ):
            subprocess.run(["openssl", *args], check=True, capture_output=True)
        with open(f"{t}/srv.ext", "w") as f:
            f.write("subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n")
        subprocess.run(["openssl", "x509", "-req", "-in", f"{t}/srv.csr", "-CA", f"{t}/ca.crt",
                        "-CAkey", f"{t}/ca.key", "-CAcreateserial", "-days", "1",
                        "-extfile", f"{t}/srv.ext", "-out", f"{t}/srv.crt"], check=True, capture_output=True)
        with open(f"{t}/relay-health.json", "w") as f:
            f.write('{"generated": "2026-01-01T00:00:00Z", "vantage": "probe", "relays": []}')

    def publish(self, target, ca_bundle=None):
        env = {k: v for k, v in os.environ.items() if k not in ("CURL_CA_BUNDLE", "SSL_CERT_FILE", "SSL_CERT_DIR")}
        env.update(GOATNET_ID="probe-net", GOATNET_SUMMARY_TARGETS=target, CROSS_FLEET_TOKEN=TOKEN,
                   RELAY_HEALTH_JSON=os.path.join(self.tmp, "relay-health.json"))
        if ca_bundle:
            env["CURL_CA_BUNDLE"] = ca_bundle
        return subprocess.run(["bash", os.path.join(HEALTH, "goatnet-summary-publish.sh")],
                              env=env, capture_output=True, text=True, timeout=60)

    def tls_ingest(self):
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(os.path.join(self.tmp, "srv.crt"), os.path.join(self.tmp, "srv.key"))
        srv = serve(ctx)
        self.addCleanup(srv.shutdown)
        return srv, f"https://127.0.0.1:{srv.server_address[1]}"

    def test_untrusted_certificate_gets_no_request(self):
        srv, url = self.tls_ingest()
        out = self.publish(url)
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(srv.seen, [], "the token was sent to an ingest whose certificate does not verify")
        self.assertIn("http=000", out.stderr)

    def test_trusted_certificate_gets_the_post(self):
        srv, url = self.tls_ingest()
        out = self.publish(url, ca_bundle=os.path.join(self.tmp, "ca.crt"))
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(len(srv.seen), 1, out.stderr)
        path, auth, _ = srv.seen[0]
        self.assertEqual(path, "/probe-net")
        self.assertEqual(auth, f"Bearer {TOKEN}")

    def test_plain_http_target_gets_nothing(self):
        srv = serve()
        self.addCleanup(srv.shutdown)
        out = self.publish(f"http://127.0.0.1:{srv.server_address[1]}")
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(srv.seen, [], "the token was sent over plain http")


if __name__ == "__main__":
    unittest.main()
