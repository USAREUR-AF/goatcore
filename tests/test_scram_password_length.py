"""The Postgres superuser password is at least 14 bytes before mgmt-host.yml or
ory-deploy.yml touches a host, and the SPIRE datastore password before the spire
role creates its role.

Kratos, Hydra and the SPIRE server log in with them over SCRAM-SHA-256, which keys
an HMAC with the password, and the Go FIPS module refuses an HMAC key under 112
bits: Kratos on its FIPS image (fips140=only) does not start on a shorter one (design
validated-encryption-every-hop.md §6.1). Each case runs the file's own assert task
on localhost and checks that 13 characters are refused, 14 and 43 pass, and that
the value never appears in ansible's output.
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

# file under ops/ansible -> (assert task name, the password variable it checks)
PLAYS = {
    "mgmt-host.yml": ("POSTGRES_SUPERUSER_PASSWORD is at least 14 bytes (a SCRAM password on the Go FIPS module)",
                      "postgres_superuser_password"),
    "ory-deploy.yml": ("The Postgres superuser password is at least 14 bytes (a SCRAM password on the Go FIPS module)",
                       "postgres_superuser_password"),
    "roles/spire/tasks/main.yml": ("spire | the datastore password is at least 14 bytes (a SCRAM password on the Go FIPS module)",
                                   "spire_db_password"),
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


def run_assert(task, var, password):
    with tempfile.TemporaryDirectory() as d:
        play = [{"hosts": "localhost", "connection": "local", "gather_facts": False,
                 "vars": {"_ory_is_primary": True, "spire_db_password_env_prefix": "ZAGROS"}, "tasks": [task]}]
        book = os.path.join(d, "play.yml")
        with open(book, "w") as f:
            yaml.safe_dump(play, f)
        extra = os.path.join(d, "extra.yml")
        with open(extra, "w") as f:
            yaml.safe_dump({var: password}, f)
        env = dict(os.environ, ANSIBLE_LOCALHOST_WARNING="false", ANSIBLE_INVENTORY_UNPARSED_WARNING="false")
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-vvv", book, "-e", "@" + extra],
                           capture_output=True, text=True, cwd=d, env=env)
        return r.returncode, r.stdout + r.stderr


class ScramPasswordLength(unittest.TestCase):
    def test_each_play_refuses_under_14_and_never_prints_the_value(self):
        if not shutil.which("ansible-playbook"):
            if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
                self.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
            self.skipTest("ansible-playbook is required")
        for play, (name, var) in PLAYS.items():
            task = find_task(yaml.safe_load((ANSIBLE / play).read_text()), name)
            self.assertIsNotNone(task, f"{play}: no assert named {name!r}")
            for password, ok in (("Qz7Wk-thirteen"[:13], False), ("Qz7Wk-fourteen", True),
                                 ("Qz7Wk-" + "x" * 37, True)):
                with self.subTest(play=play, length=len(password)):
                    code, out = run_assert(task, var, password)
                    self.assertEqual(code == 0, ok, out[-2000:])
                    self.assertNotIn(password[:5], out, "the value, or its start, is in ansible's output")
                    if not ok:
                        self.assertIn(f"is {len(password)} characters", out)


if __name__ == "__main__":
    unittest.main()
