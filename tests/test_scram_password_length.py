"""The Postgres superuser password is at least 14 bytes before mgmt-host.yml or
ory-deploy.yml touches a host, and the SPIRE datastore password before the spire
role creates its role.

Kratos, Hydra and the SPIRE server log in with them over SCRAM-SHA-256, which keys
an HMAC with the password, and the Go FIPS module refuses an HMAC key under 112
bits: Kratos on its FIPS image (fips140=only) does not start on a shorter one (design
validated-encryption-every-hop.md §6.1). Each case runs the file's own assert task
on localhost: with that component's FIPS image pinned, 13 characters are refused
and 14 and 43 pass; on the upstream image, or with none pinned, the check does not
apply and 13 passes; the value never appears in ansible's output.
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
ANSIBLE = ROOT / "ops/ansible"

FIPS_KRATOS = "ghcr.io/usareur-af/goat-ory-kratos-fips:sha-66e1cb8@sha256:" + "a" * 64
UPSTREAM_KRATOS = "oryd/kratos:v1.3.1@sha256:" + "b" * 64
FIPS_SPIRE = "ghcr.io/usareur-af/goat-spire-server-fips:sha-d900865@sha256:" + "c" * 64
UPSTREAM_SPIRE = "ghcr.io/spiffe/spire-server:1.11.2@sha256:" + "d" * 64

# file under ops/ansible -> (assert task name, the password variable it checks,
# the image variable that turns it on, that component's FIPS image, its upstream image)
PLAYS = {
    "mgmt-host.yml": ("POSTGRES_SUPERUSER_PASSWORD is at least 14 bytes (a SCRAM password on the Go FIPS module)",
                      "postgres_superuser_password", "ory_kratos_image", FIPS_KRATOS, UPSTREAM_KRATOS),
    "ory-deploy.yml": ("The Postgres superuser password is at least 14 bytes (a SCRAM password on the Go FIPS module)",
                       "postgres_superuser_password", "ory_kratos_image", FIPS_KRATOS, UPSTREAM_KRATOS),
    "roles/spire/tasks/main.yml": ("spire | the datastore password is at least 14 bytes (a SCRAM password on the Go FIPS module)",
                                   "spire_db_password", "spire_server_image", FIPS_SPIRE, UPSTREAM_SPIRE),
}


def find_task(node, name):
    if isinstance(node, list):
        for item in node:
            found = find_task(item, name)
            if found:
                return found
    elif isinstance(node, dict):
        if node.get("name") == name and "ansible.builtin.assert" in node:
            return node
        for key in ("tasks", "pre_tasks", "post_tasks", "block", "rescue", "always"):
            found = find_task(node.get(key), name)
            if found:
                return found
    return None


def run_assert(task, extra_vars):
    with tempfile.TemporaryDirectory() as d:
        play = [{"hosts": "localhost", "connection": "local", "gather_facts": False,
                 "vars": {"_ory_is_primary": True, "spire_db_password_env_prefix": "ZAGROS"}, "tasks": [task]}]
        book = os.path.join(d, "play.yml")
        with open(book, "w") as f:
            yaml.safe_dump(play, f)
        extra = os.path.join(d, "extra.yml")
        with open(extra, "w") as f:
            yaml.safe_dump(extra_vars, f)
        env = dict(os.environ, ANSIBLE_LOCALHOST_WARNING="false", ANSIBLE_INVENTORY_UNPARSED_WARNING="false")
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-vvv", book, "-e", "@" + extra],
                           capture_output=True, text=True, cwd=d, env=env)
        return r.returncode, r.stdout + r.stderr


class ScramPasswordLength(unittest.TestCase):
    def setUp(self):
        if not shutil.which("ansible-playbook"):
            if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
                self.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
            self.skipTest("ansible-playbook is required")

    def cases(self, image_of, expect_refused):
        for play, (name, var, image_var, fips, upstream) in PLAYS.items():
            task = find_task(yaml.safe_load((ANSIBLE / play).read_text()), name)
            self.assertIsNotNone(task, f"{play}: no assert named {name!r}")
            image = image_of(fips, upstream)
            for password in ("Qz7Wk-thirteen"[:13], "Qz7Wk-fourteen", "Qz7Wk-" + "x" * 37):
                refused = expect_refused and len(password) < 14
                with self.subTest(play=play, image=image, length=len(password)):
                    extra = {var: password}
                    if image is not None:
                        extra[image_var] = image
                    code, out = run_assert(task, extra)
                    self.assertEqual(code != 0, refused, out[-2000:])
                    self.assertNotIn(password[:5], out, "the value, or its start, is in ansible's output")
                    if refused:
                        self.assertIn(f"is {len(password)} characters", out)

    def test_with_the_fips_image_pinned_under_14_is_refused(self):
        self.cases(lambda fips, upstream: fips, expect_refused=True)

    def test_on_the_upstream_image_a_short_password_still_runs(self):
        self.cases(lambda fips, upstream: upstream, expect_refused=False)

    def test_with_no_image_pinned_a_short_password_still_runs(self):
        # mgmt-host.yml then falls back to the compose file's upstream Kratos default.
        self.cases(lambda fips, upstream: None, expect_refused=False)

if __name__ == "__main__":
    unittest.main()
