"""A grant-keyd in standby is configured to publish nothing and to need no portal.

A joining site's key service runs in standby (ADR 1164): another site's key service
answers for the goatnet's release-sets, one writer of keys/** at a time. join-node
deploys it with grant_keyd_standby=true. The role then renders "standby": true into
the daemon's config, leaves out the portal (a joining site has none until gate rows
I1 and I4), and needs no portal URI prefix, even where the site's group_vars, copied
from its founder, name a portal.

The test renders the role's config.json.j2 with ansible-playbook (the template
lookup, with the role's defaults loaded) and reads the JSON.

Checked:
  - standby, with a portal URL set: "standby": true, no portal fields, no prefix needed;
  - not standby: "standby": false and the portal fields as before.

Run: python3 -m pytest tests/test_grant_keyd_standby_config.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import textwrap
import unittest

ROOT = Path(__file__).resolve().parents[1]
ROLE = ROOT / "ops/ansible/roles/grant-keyd"


def require_ansible_playbook(case):
    if shutil.which("ansible-playbook"):
        return
    if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
        case.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
    case.skipTest("ansible-playbook is required")


class StandbyConfig(unittest.TestCase):
    def setUp(self):
        require_ansible_playbook(self)
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)

    def render(self, extra):
        out = self.tmp / "config.json"
        play = self.tmp / "play.yml"
        play.write_text(textwrap.dedent(f"""\
            - hosts: localhost
              connection: local
              gather_facts: false
              vars_files:
                - {ROLE}/defaults/main.yml
              vars:
                site_id: zagros-b
                spire_trust_domain: zagros-b.zagros.lan
                grant_keyd_portal_token: "{'t' * 40}"
              tasks:
                - ansible.builtin.copy:
                    dest: {out}
                    content: "{{{{ lookup('template', '{ROLE}/templates/config.json.j2') }}}}"
            """))
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", str(play), "-e", json.dumps(extra)],
                           env=dict(os.environ, ANSIBLE_NOCOLOR="1"), capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return json.loads(out.read_text())

    def test_standby_publishes_nothing_and_needs_no_portal(self):
        cfg = self.render({"grant_keyd_standby": True, "grant_keyd_portal_url": "http://goat-zenoh-portal:8090"})
        self.assertIs(cfg["standby"], True)
        for key in ("portal_url", "portal_token", "portal_uri_prefix", "portal_ca_bundle"):
            self.assertNotIn(key, cfg)
        self.assertEqual(cfg["release_sets"], {})

    def test_not_standby_keeps_the_portal(self):
        cfg = self.render({"portal_cert_sign_uri_prefix": "urn:goat:zagros:org="})
        self.assertIs(cfg["standby"], False)
        self.assertEqual(cfg["portal_url"], "http://goat-zenoh-portal:8090")
        self.assertEqual(cfg["portal_uri_prefix"], "urn:goat:zagros:org=")


if __name__ == "__main__":
    unittest.main()
