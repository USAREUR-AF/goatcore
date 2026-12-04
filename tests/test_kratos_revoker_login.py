#!/usr/bin/env python3
"""The Kratos revoker role gets a login per site, and the runner its DSN.

ops/postgres/spock/revocation-guard/kratos.sql creates goat_identity_revoker
NOLOGIN; its only grant is EXECUTE on goat_revoke_identity. ory-narrow-repset
generates the role's password once per site on the host, in a root-only file
kept with the host's other database secrets, and gives the role a login with it.
onboard-runner reads the same file and hands the runner GOAT_KRATOS_REVOKER_DSN
in its 0600 .env. The password is never in the repository or a task's output."""
from pathlib import Path
import re
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
PER_DB = ROOT / "ops/ansible/roles/ory-narrow-repset/tasks/per_db.yml"
RUNNER_TASKS = ROOT / "ops/ansible/roles/onboard-runner/tasks/main.yml"
RUNNER_ENV = ROOT / "ops/ansible/roles/onboard-runner/templates/onboard-runner.env.j2"
RUNNER_DEFAULTS = ROOT / "ops/ansible/roles/onboard-runner/defaults/main.yml"
SECRET_FILE = "/etc/goat/kratos-revoker.env"


def tasks(path):
    out = []
    def walk(items):
        for t in items or []:
            if isinstance(t, dict):
                out.append(t)
                walk(t.get("block"))
    walk(yaml.safe_load(path.read_text()))
    return out


def named(path, fragment):
    found = [t for t in tasks(path) if fragment in str(t.get("name", ""))]
    if len(found) != 1:
        raise AssertionError(f"{path.name}: want one task naming {fragment!r}, found {len(found)}")
    return found[0]


class RevokerLogin(unittest.TestCase):
    def test_the_password_is_generated_once_on_the_host_root_only(self):
        t = named(PER_DB, "revoker password")
        text = yaml.safe_dump(t, width=10**6)
        self.assertIn(SECRET_FILE, text)
        self.assertIn("umask 077", text)
        self.assertIn("openssl rand -hex 32", text)
        self.assertRegex(text, r"\[ -s " + re.escape(SECRET_FILE) + r" \] \|\|")
        self.assertIs(t.get("no_log"), True)
        self.assertIn("ory_spock_db == 'kratos'", str(t.get("when")))

    def test_the_role_gets_its_login_from_that_file_never_printed(self):
        t = named(PER_DB, "give the revoker its login")
        text = yaml.safe_dump(t, width=10**6)
        self.assertIn("ALTER ROLE goat_identity_revoker LOGIN PASSWORD", text)
        self.assertIn(SECRET_FILE, text)
        self.assertIs(t.get("no_log"), True)
        self.assertNotIn("-v", (t.get("ansible.builtin.command") or {}).get("argv", []),
                         "a psql variable puts the password in the process list")
        self.assertIn("ory_spock_db == 'kratos'", str(t.get("when")))

    def test_the_runner_reads_the_same_file_and_renders_the_dsn(self):
        t = named(RUNNER_TASKS, "revoker password")
        self.assertIn(SECRET_FILE, yaml.safe_dump(t))
        self.assertIs(t.get("no_log"), True)
        env = RUNNER_ENV.read_text()
        m = re.search(r"\{% if onboard_runner_kratos_revoker_password[^%]*%\}(.*?)\{% endif %\}", env, re.S)
        self.assertIsNotNone(m, "the DSN is rendered only when the site has a revoker password")
        self.assertIn("GOAT_KRATOS_REVOKER_DSN=host={{ onboard_runner_kratos_postgres_host }} port=5432 "
                      "dbname=kratos user=goat_identity_revoker password={{ onboard_runner_kratos_revoker_password }}",
                      m.group(1))
        defaults = yaml.safe_load(RUNNER_DEFAULTS.read_text())
        self.assertEqual(defaults.get("onboard_runner_kratos_revoker_password"), "")

    def test_no_password_is_in_the_repository(self):
        for p in (PER_DB, RUNNER_TASKS, RUNNER_ENV, RUNNER_DEFAULTS):
            self.assertNotRegex(p.read_text(), r"goat_identity_revoker[^\n]*password=[0-9a-f]{16,}")


if __name__ == "__main__":
    unittest.main()
