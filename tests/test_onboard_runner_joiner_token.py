#!/usr/bin/env python3
"""A joining site's onboard runner uses its founder's NetBird API token.

A joining site (join_founder_site in its group_vars) replicates the founder's
NetBird: it has no API token of its own and uses the founder's
(docs/design/goatbuilder-build-targets.md). The onboard runner reads the token
from the deploy environment, names it in the runner's goat profile
(NETBIRD_TOKEN_ENV) and writes it into the runner's env file under that name.
So at a joining site all three use <FOUNDER>_NB_API_TOKEN, and at the founder
its own. The secrets scan that join-node and goatbuilder doctor require by
name (ops/scripts/deploy-secrets-needed.py) names the same variable."""
import importlib.util
import json
import os
import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULTS = ROOT / "ops/ansible/roles/onboard-runner/defaults/main.yml"
TEMPLATE = ROOT / "ops/ansible/roles/onboard-runner/templates/onboard-runner.env.j2"
SCAN = ROOT / "ops/scripts/deploy-secrets-needed.py"

PLAY = """- hosts: localhost
  gather_facts: false
  vars_files: [{defaults}]
  tasks:
    - ansible.builtin.copy:
        dest: "{{{{ out }}}}"
        content: "{{{{ {{'env': onboard_runner_netbird_token_env, 'token': onboard_runner_nb_api_token}} | to_json }}}}"
"""


def rendered(env, **extra):
    with tempfile.TemporaryDirectory() as d:
        play = Path(d) / "play.yml"
        out = Path(d) / "out.json"
        play.write_text(PLAY.format(defaults=DEFAULTS))
        args = ["ansible-playbook", "-i", "localhost,", "-c", "local", str(play), "-e", f"out={out}",
                "-e", "public_mgmt_fqdn=netbird.zagros.example.org"]
        for k, v in extra.items():
            args += ["-e", f"{k}={v}"]
        r = subprocess.run(args, capture_output=True, text=True, timeout=120, env={**os.environ, **env})
        if r.returncode != 0:
            raise AssertionError(r.stdout[-2000:] + r.stderr[-2000:])
        return json.loads(out.read_text())


TOKENS = {"ZAGROS_NB_API_TOKEN": "founder-token", "BETA_NB_API_TOKEN": "joiner-token"}


@unittest.skipUnless(shutil.which("ansible-playbook"), "needs ansible-core (CI installs it)")
class RoleDefaults(unittest.TestCase):
    def test_the_founder_uses_its_own_token(self):
        self.assertEqual(rendered(TOKENS, site_id="zagros"), {"env": "ZAGROS_NB_API_TOKEN", "token": "founder-token"})

    def test_a_joining_site_uses_its_founders_token(self):
        self.assertEqual(rendered(TOKENS, site_id="beta", join_founder_site="zagros"),
                         {"env": "ZAGROS_NB_API_TOKEN", "token": "founder-token"})

    def test_an_empty_founder_name_is_the_sites_own(self):
        self.assertEqual(rendered(TOKENS, site_id="zagros-b", join_founder_site="")["env"], "ZAGROS_B_NB_API_TOKEN")


class EnvFile(unittest.TestCase):
    def test_the_env_file_writes_the_token_under_the_name_the_profile_reads(self):
        line = [l for l in TEMPLATE.read_text().splitlines() if l.endswith("={{ onboard_runner_nb_api_token }}")]
        self.assertEqual(line, ["{{ onboard_runner_netbird_token_env }}={{ onboard_runner_nb_api_token }}"])


def load_scan():
    spec = importlib.util.spec_from_file_location("deploy_secrets_needed", SCAN)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class SecretsScan(unittest.TestCase):
    def needed(self, group_vars):
        root = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, root)

        def write(rel, text):
            p = Path(root) / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(textwrap.dedent(text))
        write("ops/ansible/runner-deploy.yml", '- hosts: "{{ target }}"\n  roles: [runner]\n')
        write("ops/ansible/group_vars/beta_hosts/vars.yml", group_vars)
        write("ops/ansible/roles/runner/defaults/main.yml", """\
            runner_nb: "{{ lookup('env', ((join_founder_site | default(site_id, true)) | upper | replace('-', '_')) + '_NB_API_TOKEN') }}"
            """)
        write("ops/ansible/roles/runner/tasks/main.yml", '- debug: msg="{{ runner_nb }}"\n')
        return load_scan().needed_for(root, os.path.join(root, "ops/ansible/runner-deploy.yml"), ["runner"], ["beta_hosts"])

    def test_a_joining_site_needs_its_founders_token(self):
        self.assertEqual(self.needed("site_id: beta\njoin_founder_site: zagros\n")["runner_nb"], ["ZAGROS_NB_API_TOKEN"])

    def test_a_founder_needs_its_own_token(self):
        self.assertEqual(self.needed("site_id: zagros-b\n")["runner_nb"], ["ZAGROS_B_NB_API_TOKEN"])


if __name__ == "__main__":
    unittest.main()
