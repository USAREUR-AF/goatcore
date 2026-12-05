#!/usr/bin/env python3
"""Every reader of the NetBird API token that runs at a joining site names its founder's.

A joining site (join_founder_site in its group_vars) replicates the founder's NetBird and
has no API token of its own (docs/design/join-node-site-secrets.md, section 2). So the
token's environment name is <FOUNDER>_NB_API_TOKEN at a joining site and the site's own
at the founder, wherever it is read: the mesh DNS play (goat-coredns.yml), the
dormancy report in obs.yml, the goatnet facts goat-get serves (goatnet.toml's
netbird_token_env) and the hub-directive applier's netbird_push (spock-hub-directives)."""
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
ANSIBLE = ROOT / "ops/ansible"

PLAY = """- hosts: localhost
  gather_facts: false
  vars_files: [{vars_file}]
  tasks:
    - ansible.builtin.copy:
        dest: "{{{{ out }}}}"
        content: "{{{{ under_test | to_json }}}}"
"""


def render(expr, extra_vars_file=None, **extra):
    """`expr` (a template string as it stands in the file) rendered by Ansible with `extra`."""
    with tempfile.TemporaryDirectory() as d:
        vf = Path(d) / "vars.yml"
        vf.write_text(yaml.safe_dump({"under_test": expr}))
        files = [str(vf)] + ([str(extra_vars_file)] if extra_vars_file else [])
        play = Path(d) / "play.yml"
        play.write_text(PLAY.format(vars_file=", ".join(files)))
        out = Path(d) / "out.json"
        args = ["ansible-playbook", "-i", "localhost,", "-c", "local", str(play), "-e", f"out={out}"]
        for k, v in extra.items():
            args += ["-e", f"{k}={v}"]
        r = subprocess.run(args, capture_output=True, text=True, timeout=120)
        if r.returncode != 0:
            raise AssertionError(r.stdout[-2000:] + r.stderr[-2000:])
        return json.loads(out.read_text())


def coredns_name():
    play = yaml.safe_load((ANSIBLE / "goat-coredns.yml").read_text())
    return next(p["vars"]["netbird_api_token_envvar"] for p in play if "netbird_api_token_envvar" in (p.get("vars") or {}))


def dormancy_block():
    for p in yaml.safe_load((ANSIBLE / "obs.yml").read_text()):
        for t in p.get("tasks") or []:
            if isinstance(t, dict) and "dormancy_report_netbird_mgmt_url" in str(t.get("when")) and "block" in t:
                return t
    raise AssertionError("obs.yml has no dormancy-report block")


def role_default(role, *path):
    v = yaml.safe_load((ANSIBLE / "roles" / role / "defaults/main.yml").read_text())
    for k in path:
        v = v[k]
    return v


READERS = {
    "goat-coredns.yml": coredns_name,
    "obs.yml dormancy report": lambda: dormancy_block()["vars"]["dormancy_report_netbird_token_env"],
    "goat-get goatnet.toml": lambda: role_default("goat-get", "goat_get_goatnet_facts", "netbird_token_env"),
    "spock-hub-directives": lambda: role_default("spock-hub-directives", "spock_hub_directives_netbird_token_env"),
}


@unittest.skipUnless(shutil.which("ansible-playbook"), "needs ansible-core (CI installs it)")
class Readers(unittest.TestCase):
    def test_a_joining_site_names_its_founders_token(self):
        for name, expr in READERS.items():
            with self.subTest(name):
                self.assertEqual(render(expr(), site_id="beta", join_founder_site="zagros"), "ZAGROS_NB_API_TOKEN")

    def test_a_founder_names_its_own(self):
        for name, expr in READERS.items():
            with self.subTest(name):
                self.assertEqual(render(expr(), site_id="zagros-b"), "ZAGROS_B_NB_API_TOKEN")
                self.assertEqual(render(expr(), site_id="zagros-b", join_founder_site=""), "ZAGROS_B_NB_API_TOKEN")

    def test_the_dormancy_report_prefers_the_founder_over_site_id_upper(self):
        # founder.sh and goatlite-render.py write site_id_upper for every site, the joiner's included.
        expr = READERS["obs.yml dormancy report"]()
        self.assertEqual(render(expr, site_id="beta", site_id_upper="BETA", join_founder_site="zagros"), "ZAGROS_NB_API_TOKEN")
        self.assertEqual(render(expr, site_id="beta", site_id_upper="BETA"), "BETA_NB_API_TOKEN")


class DormancyBlock(unittest.TestCase):
    def test_every_token_read_in_the_block_goes_through_the_one_name(self):
        text = yaml.safe_dump(dormancy_block()["block"])
        self.assertNotIn("_NB_API_TOKEN", text.replace("dormancy_report_netbird_token_env", ""))
        self.assertIn("lookup('env', dormancy_report_netbird_token_env)", text)


if __name__ == "__main__":
    unittest.main()
