"""The netbird-dashboard role's client tasks (roles/netbird-dashboard/tasks/
oidc-client.yml) for a confidential client, the hub's own site's: Hydra never
returns a client's secret, so a rerun checks it at Hydra's token endpoint and
writes a new one.

Runs the tasks on localhost against a stand-in Hydra (admin API and token
endpoint) on a loopback port. Skipped, and saying so, when ansible-playbook is
not on PATH.
"""
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import unittest
from urllib.parse import parse_qs

import yaml

from test_dashboard_client_at_hub import Hydra as AdminHydra, writes

ANSIBLE = Path(__file__).resolve().parents[2]
SECRET = "s" * 40
URL = "https://dashboard.zagros.zagros.example.org"


class Hydra(AdminHydra):
    """Adds the token endpoint: a wrong secret is 401 invalid_client, the
    right one with a code Hydra never issued 400 invalid_grant."""
    token_status = None

    def do_POST(self):
        if self.path != "/oauth2/token":
            return super().do_POST()
        form = {k: v[0] for k, v in parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode()).items()}
        AdminHydra.seen.append(("TOKEN", self.path, {"client_id": form.get("client_id")}))
        if Hydra.token_status:
            return self._reply(Hydra.token_status, b'{"error":"server_error"}')
        c = AdminHydra.clients.get(form.get("client_id"), {})
        if c.get("client_secret") != form.get("client_secret"):
            return self._reply(401, b'{"error":"invalid_client"}')
        self._reply(400, b'{"error":"invalid_grant"}')


@unittest.skipUnless(shutil.which("ansible-playbook"), "ansible-playbook is not on PATH")
class ConfidentialClientSecret(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Hydra)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.url = f"http://127.0.0.1:{cls.server.server_address[1]}"

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()

    def setUp(self):
        AdminHydra.seen = []
        AdminHydra.clients = {}
        Hydra.token_status = None

    def run_tasks(self, secret=SECRET):
        play = [{"hosts": "localhost", "gather_facts": False, "connection": "local",
                 "tasks": [{"ansible.builtin.include_role": {"name": "netbird-dashboard",
                                                             "tasks_from": "oidc-client.yml"}}]}]
        extra = {"site_id": "zagros", "site_dns_zone": "zagros.example.org",
                 "netbird_dashboard_read_only": False,
                 "netbird_dashboard_oidc_client_secret": secret,
                 "netbird_dashboard_hydra_admin_url": self.url, "netbird_dashboard_hydra_public_url": self.url,
                 "netbird_dashboard_oidc_redirect_uris_effective": [URL + "/peers"],
                 "netbird_dashboard_post_logout_redirect_uris": [URL + "/"]}
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "play.yml").write_text(yaml.safe_dump(play))
            (Path(tmp) / "extra.yml").write_text(yaml.safe_dump(extra))
            env = dict(os.environ, ANSIBLE_NOCOLOR="1", ANSIBLE_LOCALHOST_WARNING="False",
                       ANSIBLE_ROLES_PATH=str(ANSIBLE / "roles"))
            p = subprocess.run(["ansible-playbook", "-i", "localhost,", str(Path(tmp) / "play.yml"),
                                "-e", f"@{Path(tmp) / 'extra.yml'}"],
                               capture_output=True, text=True, env=env, cwd=ANSIBLE)
        return p.returncode, p.stdout + p.stderr

    def test_a_rerun_with_the_same_secret_writes_nothing(self):
        rc, out = self.run_tasks()
        self.assertEqual(rc, 0, out)
        (method, _, body), = writes()
        self.assertEqual((method, body["client_secret"]), ("POST", SECRET))
        AdminHydra.seen = []
        rc, out = self.run_tasks()
        self.assertEqual(rc, 0, out)
        self.assertEqual(writes(), [], out)
        self.assertEqual([s[0] for s in AdminHydra.seen if s[0] == "TOKEN"], ["TOKEN"], out)

    def test_a_new_secret_reaches_hydra(self):
        rc, out = self.run_tasks()
        self.assertEqual(rc, 0, out)
        AdminHydra.seen = []
        rc, out = self.run_tasks(secret="t" * 40)
        self.assertEqual(rc, 0, out)
        (method, _, body), = writes()
        self.assertEqual((method, body["client_secret"]), ("PUT", "t" * 40))
        self.assertNotIn("t" * 40, out, "the secret is never printed")

    def test_no_answer_about_the_secret_stops_before_a_write(self):
        rc, out = self.run_tasks()
        self.assertEqual(rc, 0, out)
        AdminHydra.seen = []
        Hydra.token_status = 403
        rc, out = self.run_tasks(secret="t" * 40)
        self.assertNotEqual(rc, 0, out)
        self.assertIn("Nothing was", out)
        self.assertEqual(writes(), [], out)


if __name__ == "__main__":
    unittest.main()
