"""files/ory-passkey-gaps.py against a stand-in Kratos admin API: which active
identities have no passwordless passkey, across pages, and what an unreadable
API returns.

Run: python3 -m unittest ops/ansible/roles/ory/tests/test_ory_passkey_gaps.py
"""
import http.server
import json
import pathlib
import subprocess
import sys
import threading
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parents[1] / "files/ory-passkey-gaps.py"


def ident(n, state="active", passkeys=()):
    creds = {"webauthn": {"config": {"credentials": [{"is_passwordless": p} for p in passkeys]}}} if passkeys else {}
    return {"id": f"id-{n}", "state": state, "traits": {"email": f"p{n}@example.org"}, "credentials": creds}


PAGES = {
    "": [ident(1, passkeys=[True]), ident(2), ident(3, passkeys=[False])],
    "t2": [ident(4, state="inactive"), ident(5, passkeys=[False, True]), ident(6)],
}


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        token = self.path.split("page_token=")[1] if "page_token=" in self.path else ""
        body = json.dumps(PAGES[token]).encode()
        self.send_response(200)
        if token == "":
            self.send_header("Link", '</admin/identities?page_size=250&include_credential=webauthn&page_token=t2>; rel="next"')
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class PasskeyGaps(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()

    def run_script(self, url):
        return subprocess.run([sys.executable, str(SCRIPT), url], capture_output=True, text=True, timeout=30)

    def test_lists_active_identities_without_a_passwordless_passkey_on_every_page(self):
        out = self.run_script(f"http://127.0.0.1:{self.server.server_port}")
        self.assertEqual(out.returncode, 1, out.stderr)
        self.assertEqual(out.stdout.split("\n")[:-1], ["id-2 p2@example.org", "id-3 p3@example.org", "id-6 p6@example.org"])

    def test_unreadable_api_checks_nothing_and_says_so(self):
        out = self.run_script("http://127.0.0.1:9")
        self.assertEqual(out.returncode, 2)
        self.assertIn("cannot read identities", out.stderr)


if __name__ == "__main__":
    unittest.main()
