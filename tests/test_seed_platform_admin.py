#!/usr/bin/env python3
"""ops/e2e/vm/seed-platform-admin.py: one synthetic platform administrator on a
lab goatnet's founder, with a password and an enrolled TOTP second factor, for
the drills that measure the web path at aal2 (gate rows I4 and I5). Exercised
against a stand-in for Kratos's admin and public APIs."""
import base64
import hashlib
import hmac
import json
import os
import stat
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

ROOT = Path(__file__).resolve().parents[1]
SEED = ROOT / "ops/e2e/vm/seed-platform-admin.py"
SECRET = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP"


def totp(secret, at=None):
    key = base64.b32decode(secret, casefold=True)
    mac = hmac.new(key, struct.pack(">Q", int(at or time.time()) // 30), hashlib.sha1).digest()
    off = mac[-1] & 0x0F
    return "%06d" % ((struct.unpack(">I", mac[off:off + 4])[0] & 0x7FFFFFFF) % 1000000)


class Kratos:
    """Identities, password logins and TOTP enrolment, as Kratos answers them."""

    def __init__(self, accept_totp=True):
        self.identities, self.sessions, self.accept_totp = {}, {}, accept_totp

    def by_email(self, email):
        return [i for i in self.identities.values() if i["traits"]["email"] == email]

    def handler(self):
        k = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def reply(self, code, body=None):
                data = json.dumps(body).encode() if body is not None else b""
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def body(self):
                return json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")

            def do_GET(self):
                u = urlparse(self.path)
                q = parse_qs(u.query)
                if u.path == "/admin/identities":
                    return self.reply(200, k.by_email(q.get("credentials_identifier", [""])[0]))
                if u.path == "/self-service/login/api":
                    return self.reply(200, {"id": "login-flow"})
                if u.path == "/self-service/settings/api":
                    if self.headers.get("X-Session-Token") not in k.sessions:
                        return self.reply(401, {"error": {"id": "session_inactive"}})
                    return self.reply(200, {"id": "settings-flow", "ui": {"nodes": [
                        {"attributes": {"id": "totp_qr"}},
                        {"attributes": {"id": "totp_secret_key", "text": {"text": SECRET}}}]}})
                return self.reply(404, {})

            def do_POST(self):
                u = urlparse(self.path)
                b = self.body()
                if u.path == "/admin/identities":
                    if k.by_email(b["traits"]["email"]):
                        return self.reply(409, {"error": {"reason": "exists"}})
                    i = dict(b, id=str(uuid.uuid4()), credentials={"password": {}})
                    k.identities[i["id"]] = i
                    return self.reply(201, i)
                if u.path == "/self-service/login" and b.get("method") == "password":
                    for i in k.by_email(b.get("identifier")):
                        if i["credentials_in"]["password"]["config"]["password"] == b.get("password"):
                            tok = str(uuid.uuid4())
                            k.sessions[tok] = i["id"]
                            return self.reply(200, {"session_token": tok})
                    return self.reply(400, {"error": "bad credentials"})
                if u.path == "/self-service/settings" and b.get("method") == "totp":
                    ident = k.sessions.get(self.headers.get("X-Session-Token"))
                    if not ident or not k.accept_totp or b.get("totp_code") != totp(SECRET):
                        return self.reply(400, {"ui": {"messages": [{"text": "code invalid"}]}})
                    k.identities[ident]["credentials"]["totp"] = {}
                    return self.reply(200, {"state": "success"})
                return self.reply(404, {})

            def do_DELETE(self):
                ident = urlparse(self.path).path.rsplit("/", 1)[-1]
                if k.identities.pop(ident, None) is None:
                    return self.reply(404, {})
                return self.reply(204)

        return H


class Seed(unittest.TestCase):
    def serve(self, kratos):
        # Kratos's admin import keeps the plaintext it was given only to hash it;
        # the stand-in keeps it so its login can check it.
        orig = kratos.handler()

        class Keep(orig):
            def do_POST(self):
                if urlparse(self.path).path == "/admin/identities":
                    raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                    b = json.loads(raw)
                    if kratos.by_email(b["traits"]["email"]):
                        return self.reply(409, {})
                    i = dict(b, id=str(uuid.uuid4()), credentials={"password": {}}, credentials_in=b["credentials"])
                    kratos.identities[i["id"]] = i
                    return self.reply(201, {k: v for k, v in i.items() if k != "credentials_in"})
                return orig.do_POST(self)

        srv = ThreadingHTTPServer(("127.0.0.1", 0), Keep)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        return f"http://127.0.0.1:{srv.server_port}"

    def run_seed(self, url, *args):
        return subprocess.run([sys.executable, str(SEED), *args, "--kratos-admin", url, "--kratos-public", url],
                              capture_output=True, text=True, timeout=30)

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = Path(d.name)

    def test_seed_makes_a_platform_admin_with_totp_and_a_0600_file(self):
        k = Kratos()
        url = self.serve(k)
        out = self.dir / "admin.secret"
        p = self.run_seed(url, "seed", "--email", "drill-admin@example.org", "--out", str(out))
        self.assertEqual(p.returncode, 0, p.stderr)
        [ident] = k.by_email("drill-admin@example.org")
        self.assertEqual(ident["metadata_public"]["groups"], ["PLATFORM-ADMIN"])
        self.assertIn("totp", ident["credentials"])
        self.assertEqual(stat.S_IMODE(os.stat(out).st_mode), 0o600)
        rec = json.loads(out.read_text())
        self.assertEqual(rec["email"], "drill-admin@example.org")
        self.assertEqual(rec["totp_secret"], SECRET)
        self.assertGreaterEqual(len(rec["password"]), 20)
        self.assertEqual(rec["identity_id"], ident["id"])
        for secret in (rec["password"], SECRET):
            self.assertNotIn(secret, p.stdout + p.stderr)

    def test_seed_refuses_an_existing_identity_and_leaves_it(self):
        k = Kratos()
        url = self.serve(k)
        self.assertEqual(self.run_seed(url, "seed", "--email", "a@example.org", "--out", str(self.dir / "1")).returncode, 0)
        p = self.run_seed(url, "seed", "--email", "a@example.org", "--out", str(self.dir / "2"))
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("already", p.stderr)
        self.assertEqual(len(k.by_email("a@example.org")), 1)
        self.assertFalse((self.dir / "2").exists())

    def test_seed_refuses_to_write_over_a_file(self):
        k = Kratos()
        url = self.serve(k)
        out = self.dir / "taken"
        out.write_text("x")
        p = self.run_seed(url, "seed", "--email", "b@example.org", "--out", str(out))
        self.assertNotEqual(p.returncode, 0)
        self.assertEqual(out.read_text(), "x")
        self.assertEqual(k.by_email("b@example.org"), [])

    def test_a_refused_totp_code_removes_the_half_made_identity(self):
        k = Kratos(accept_totp=False)
        url = self.serve(k)
        out = self.dir / "c.secret"
        p = self.run_seed(url, "seed", "--email", "c@example.org", "--out", str(out))
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("TOTP", p.stderr)
        self.assertEqual(k.by_email("c@example.org"), [])
        self.assertFalse(out.exists())

    def test_remove_deletes_it_and_is_quiet_when_it_is_gone(self):
        k = Kratos()
        url = self.serve(k)
        self.assertEqual(self.run_seed(url, "seed", "--email", "d@example.org", "--out", str(self.dir / "d")).returncode, 0)
        p = self.run_seed(url, "remove", "--email", "d@example.org")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(k.by_email("d@example.org"), [])
        p = self.run_seed(url, "remove", "--email", "d@example.org")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("none", p.stderr)

    def test_only_example_org_addresses(self):
        k = Kratos()
        url = self.serve(k)
        p = self.run_seed(url, "seed", "--email", "someone@mail.test", "--out", str(self.dir / "e"))
        self.assertNotEqual(p.returncode, 0)
        self.assertEqual(k.identities, {})


if __name__ == "__main__":
    unittest.main()
