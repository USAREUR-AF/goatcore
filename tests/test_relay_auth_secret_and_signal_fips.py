#!/usr/bin/env python3
"""The relay's auth secret is at least 14 bytes; signal-a keeps fips140=only.

relay-server.yml runs the netbird-relay-fips image, whose HMAC-SHA256 peer
authentication is approved use only with a key of at least 112 bits. The
play's first task in the relay block refuses a shorter nb_relay_auth_secret,
before anything touches the host, and its message gives the length, never the
value.

signal-server's image sets GODEBUG=fips140=only. A Compose GODEBUG replaces the
image's, so signal-a's GODEBUG in the mgmt-host Compose file carries
fips140=only beside its other settings.

Run: python3 -m unittest tests/test_relay_auth_secret_and_signal_fips.py -v
"""
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
PLAY = ROOT / "ops/ansible/relay-server.yml"
COMPOSE = ROOT / "ops/compose/mgmt-host/docker-compose.yml"
BLOCK = "Deploy Netbird relay container"
ASSERT = "Require an nb_relay_auth_secret of at least 14 bytes"


def relay_block():
    for play in yaml.safe_load(PLAY.read_text()):
        for task in play.get("tasks", []):
            if task.get("name") == BLOCK:
                return task["block"]
    raise AssertionError(f"{PLAY.name}: no task named {BLOCK!r}")


class RelaySecret(unittest.TestCase):
    def test_the_length_check_is_the_relay_blocks_first_task(self):
        first = relay_block()[0]
        self.assertEqual(first.get("name"), ASSERT)
        self.assertIn("(nb_relay_auth_secret | string | length) >= 14", first["ansible.builtin.assert"]["that"])

    def run_assert(self, secret):
        task = dict(relay_block()[0])
        play = [{"hosts": "localhost", "connection": "local", "gather_facts": False, "tasks": [task]}]
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "play.yml"
            p.write_text(yaml.safe_dump(play))
            v = Path(d) / "vars.json"
            v.write_text(json.dumps({"nb_relay_auth_secret": secret}))
            env = dict(os.environ, ANSIBLE_NOCOLOR="1", ANSIBLE_LOCALHOST_WARNING="false")
            return subprocess.run(["ansible-playbook", "-i", "localhost,", str(p), "-e", f"@{v}"],
                                  capture_output=True, text=True, env=env)

    @unittest.skipUnless(shutil.which("ansible-playbook") or os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE"),
                         "ansible-playbook not installed")
    def test_13_bytes_is_refused_without_printing_it_and_14_passes(self):
        short = "Qz7Lp-relay13"
        self.assertEqual(len(short), 13)
        r = self.run_assert(short)
        self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("is 13 characters", r.stdout + r.stderr)
        self.assertNotIn(short, r.stdout + r.stderr)
        r = self.run_assert(short + "x")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)


class SignalFips(unittest.TestCase):
    def test_signal_a_godebug_keeps_the_images_fips140_only(self):
        self.assertIn("ENV GODEBUG=fips140=only", (ROOT / "signal-server/Dockerfile").read_text())
        env = yaml.safe_load(COMPOSE.read_text())["services"]["signal-a"]["environment"]
        godebug = [e.split("=", 1)[1] for e in env if isinstance(e, str) and e.startswith("GODEBUG=")]
        self.assertEqual(len(godebug), 1, env)
        self.assertIn("fips140=only", godebug[0].split(","))


if __name__ == "__main__":
    unittest.main()
