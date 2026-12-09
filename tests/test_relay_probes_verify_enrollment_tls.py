#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# test_relay_probes_verify_enrollment_tls.py: the relay-health probes count an
# https endpoint as answering only when its certificate verifies.
#
# Static: no curl call in ops/relay/health/*.sh carries -k or --insecure; the
# enrollment probe in relay-health-probe.sh and the front-door and data-plane
# probes in canary-publish.sh carry --proto =https; no non-test Go file in
# ops/relay-probe sets InsecureSkipVerify (the Go :443 probe is covered by
# ops/relay-probe/probe_net_test.go).
#
# Run: canary-publish.sh's data-plane probe against a stand-in service on
# 127.0.0.1. With a certificate the client does not trust, the service reads as
# "no route"; with its CA trusted (CURL_CA_BUNDLE), it reads as 200. Its front
# door against a stand-in relay: the relay counts as answering only when its
# certificate verifies for ENROLL_HOST, through curl and through the openssl
# s_client fallback (run alone with a curl that always fails). Skips without
# curl or openssl, unless GOAT_TEST_REQUIRE_CURL=1.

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
RELAY_PROBE = os.path.join(REPO, "ops", "relay-probe")


def curl_calls(text):
    """Each curl invocation in a shell script, its continuation lines joined."""
    joined = re.sub(r"\\\n\s*", " ", text)
    return [line for line in joined.splitlines() if re.search(r"\bcurl\s", line)]


def read(path):
    with open(path) as f:
        return f.read()


class StaticTest(unittest.TestCase):
    def test_no_curl_skips_verification(self):
        scripts = sorted(n for n in os.listdir(HEALTH) if n.endswith(".sh"))
        self.assertIn("relay-health-probe.sh", scripts)
        for name in scripts:
            for call in curl_calls(read(os.path.join(HEALTH, name))):
                flags = call.split("curl", 1)[1]
                self.assertNotRegex(flags, r"(^|\s)-[a-zA-Z]*k[a-zA-Z]*(\s|$)", f"{name}: -k on {call.strip()}")
                self.assertNotIn("--insecure", flags, f"{name}: {call.strip()}")

    def test_enrollment_and_mesh_probes_need_https(self):
        probes = {
            "relay-health-probe.sh": ("${enroll_fqdn}",),
            "canary-publish.sh": ("${ENROLL_HOST}", "$MESH_SERVICE_URL"),
        }
        for name, targets in probes.items():
            calls = curl_calls(read(os.path.join(HEALTH, name)))
            for target in targets:
                hits = [c for c in calls if target in c]
                self.assertTrue(hits, f"{name}: no curl call reaches {target}")
                for call in hits:
                    self.assertIn("--proto =https", call, f"{name}: {call.strip()}")

    def test_go_probe_verifies(self):
        for name in sorted(os.listdir(RELAY_PROBE)):
            if name.endswith(".go") and not name.endswith("_test.go"):
                self.assertNotIn("InsecureSkipVerify", read(os.path.join(RELAY_PROBE, name)), name)


class OK(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass


class CanaryDataPlaneTest(unittest.TestCase):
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
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(f"{t}/srv.crt", f"{t}/srv.key")
        srv = http.server.HTTPServer(("127.0.0.1", 0), OK)
        srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(srv.shutdown)
        self.url = f"https://127.0.0.1:{srv.server_address[1]}/"

    def canary(self, ca_bundle=None):
        env = {k: v for k, v in os.environ.items() if k not in ("CURL_CA_BUNDLE", "SSL_CERT_FILE", "SSL_CERT_DIR")}
        # The front door and the ingest point at closed local ports: only the
        # data-plane result is under test.
        env.update(CANARY_NAME="canary-probe", GOATNET="probe-net", ENROLL_HOST="localhost",
                   RELAY_IPS="127.0.0.1", MESH_NAME="localhost", MESH_SERVICE_URL=self.url,
                   INGEST_URLS="https://127.0.0.1:1/canary-ingest/canary-probe", CANARY_TOKEN="probe-token",
                   STATE_DIR=self.tmp, PATH=os.environ.get("PATH", ""))
        if ca_bundle:
            env["CURL_CA_BUNDLE"] = ca_bundle
        out = subprocess.run(["bash", os.path.join(HEALTH, "canary-publish.sh")],
                             env=env, capture_output=True, text=True, timeout=60)
        m = re.search(r"service=(.*)$", out.stderr, re.M)
        self.assertIsNotNone(m, out.stderr)
        return m.group(1).strip()

    def test_untrusted_certificate_is_no_route(self):
        self.assertEqual(self.canary(), "no route")

    def test_trusted_certificate_answers(self):
        self.assertEqual(self.canary(ca_bundle=os.path.join(self.tmp, "ca.crt")), "200")


def make_ca(d, name):
    subprocess.run(["openssl", "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-out", f"{d}/{name}.key"], check=True, capture_output=True)
    subprocess.run(["openssl", "req", "-x509", "-new", "-key", f"{d}/{name}.key", "-subj", f"/CN={name}",
                    "-days", "1", "-addext", "basicConstraints=critical,CA:TRUE",
                    "-addext", "keyUsage=critical,keyCertSign", "-out", f"{d}/{name}.crt"],
                   check=True, capture_output=True)
    return f"{d}/{name}.crt"


def make_server_cert(d, ca, dns_name):
    """A server certificate for dns_name issued by CA file stem ca; returns (cert, key)."""
    stem = f"{d}/{ca}-{dns_name}"
    subprocess.run(["openssl", "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-out", f"{stem}.key"], check=True, capture_output=True)
    subprocess.run(["openssl", "req", "-new", "-key", f"{stem}.key", "-subj", f"/CN={dns_name}",
                    "-out", f"{stem}.csr"], check=True, capture_output=True)
    with open(f"{stem}.ext", "w") as f:
        f.write(f"subjectAltName=DNS:{dns_name}\nextendedKeyUsage=serverAuth\n")
    subprocess.run(["openssl", "x509", "-req", "-in", f"{stem}.csr", "-CA", f"{d}/{ca}.crt",
                    "-CAkey", f"{d}/{ca}.key", "-CAcreateserial", "-days", "1",
                    "-extfile", f"{stem}.ext", "-out", f"{stem}.crt"], check=True, capture_output=True)
    return f"{stem}.crt", f"{stem}.key"


class CanaryFrontDoorTest(unittest.TestCase):
    ENROLL = "netbird.probe.example"

    def setUp(self):
        missing = [t for t in ("curl", "openssl", "bash") if not shutil.which(t)]
        if missing:
            if os.environ.get("GOAT_TEST_REQUIRE_CURL") == "1":
                self.fail(f"GOAT_TEST_REQUIRE_CURL=1 but {missing} not on PATH")
            self.skipTest(f"{missing} required")
        self.tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.tmp)
        self.ca = make_ca(self.tmp, "ca")
        make_ca(self.tmp, "other")
        # A curl that always fails, so the openssl fallback alone decides.
        self.nocurl = os.path.join(self.tmp, "nocurl")
        os.mkdir(self.nocurl)
        with open(os.path.join(self.nocurl, "curl"), "w") as f:
            f.write("#!/bin/sh\nexit 7\n")
        os.chmod(os.path.join(self.nocurl, "curl"), 0o755)

    def relay(self, ca, dns_name):
        cert, key = make_server_cert(self.tmp, ca, dns_name)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(cert, key)
        srv = http.server.HTTPServer(("127.0.0.1", 0), OK)
        srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(srv.shutdown)
        return srv.server_address[1]

    def front_door(self, port, curl=True):
        env = {k: v for k, v in os.environ.items() if k not in ("CURL_CA_BUNDLE", "SSL_CERT_FILE", "SSL_CERT_DIR")}
        path = os.environ.get("PATH", "")
        env.update(CANARY_NAME="canary-probe", GOATNET="probe-net", ENROLL_HOST=self.ENROLL,
                   RELAY_IPS="127.0.0.1", FRONT_DOOR_PORT=str(port), MESH_NAME="localhost",
                   MESH_SERVICE_URL="https://127.0.0.1:1/",
                   INGEST_URLS="https://127.0.0.1:1/canary-ingest/canary-probe", CANARY_TOKEN="probe-token",
                   STATE_DIR=self.tmp, CURL_CA_BUNDLE=self.ca, SSL_CERT_FILE=self.ca,
                   PATH=path if curl else f"{self.nocurl}:{path}")
        out = subprocess.run(["bash", os.path.join(HEALTH, "canary-publish.sh")],
                             env=env, capture_output=True, text=True, timeout=60)
        m = re.search(r"front_door=(\S+ answering)", out.stderr)
        self.assertIsNotNone(m, out.stderr)
        return m.group(1)

    def test_curl_counts_only_a_certificate_for_the_enrollment_name(self):
        self.assertEqual(self.front_door(self.relay("ca", self.ENROLL)), "1/1 answering")
        self.assertEqual(self.front_door(self.relay("ca", "other.probe.example")), "0/1 answering")
        self.assertEqual(self.front_door(self.relay("other", self.ENROLL)), "0/1 answering")

    def test_openssl_fallback_counts_only_a_certificate_for_the_enrollment_name(self):
        self.assertEqual(self.front_door(self.relay("ca", self.ENROLL), curl=False), "1/1 answering")
        self.assertEqual(self.front_door(self.relay("ca", "other.probe.example"), curl=False), "0/1 answering")
        self.assertEqual(self.front_door(self.relay("other", self.ENROLL), curl=False), "0/1 answering")


if __name__ == "__main__":
    unittest.main()
