"""Offboarding a NetBird peer removes its records: its mesh inventory line
(by peer id, or by address when the line has no id) and its host keys."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FORGET = ROOT / "ops/scripts/forget-peer-records.py"
KEYS = ROOT / "ops/scripts/goatnet-known-hosts.py"
ED = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFixtureKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"  # opsec-allow: synthetic fixture key, not a machine's


class Forget(unittest.TestCase):
    def setUp(self):
        self._t = tempfile.TemporaryDirectory()
        self.repo = Path(self._t.name)
        self.inv = self.repo / "ops/ansible/inventory"
        # The goatnet's own known_hosts (GOAT_KNOWN_HOSTS).
        self.kh = self.repo / "inventory" / "zagros" / "known_hosts"
        self.inv.mkdir(parents=True)
        (self.inv / "mgmt-hosts-mesh.ini").write_text(
            "[zagros_hosts]\nmgmt-a ansible_host=100.127.0.11 netbird_peer_id=pa\nmgmt-b ansible_host=100.127.0.12 netbird_peer_id=pb\n"
            "[zagros_obs_hosts]\nobs-1 ansible_host=100.127.0.13\n")
        for names in (["100.127.0.11", "mgmt-a"], ["100.127.0.12", "mgmt-b"], ["100.127.0.13", "obs-1"]):
            subprocess.run([sys.executable, str(KEYS), "record", str(self.kh), *names], input=ED, text=True, check=True, capture_output=True)

    def tearDown(self):
        self._t.cleanup()

    def forget(self, *args):
        env = {k: v for k, v in os.environ.items() if k not in ("GOAT_LAB_SSH", "GOAT_GOATNET")}
        env["GOAT_KNOWN_HOSTS"] = str(self.kh)
        # What the forget records for the source-of-record check stays in the test.
        env["GOAT_STANDUP_STATE_DIR"] = str(self.repo / "state")
        return subprocess.run([sys.executable, str(FORGET), "--repo", str(self.repo), *args], capture_output=True, text=True, env=env, timeout=30)

    def test_by_peer_id_the_line_and_its_keys_go(self):
        r = self.forget("--peer-id", "pb")
        self.assertEqual(r.returncode, 0, r.stderr)
        mesh = (self.inv / "mgmt-hosts-mesh.ini").read_text()
        self.assertNotIn("mgmt-b", mesh)
        self.assertIn("mgmt-a ansible_host=100.127.0.11", mesh)
        kh = (self.kh).read_text()
        self.assertNotIn("100.127.0.12", kh)
        self.assertIn("100.127.0.11,mgmt-a", kh)

    def test_the_machines_other_addresses_keep_their_keys(self):
        subprocess.run([sys.executable, str(KEYS), "record", str(self.kh), "192.0.2.12"], input=ED, text=True, check=True, capture_output=True)
        r = self.forget("--peer-id", "pb")
        self.assertEqual(r.returncode, 0, r.stderr)
        kh = (self.kh).read_text()
        self.assertNotIn("100.127.0.12", kh)
        self.assertIn("192.0.2.12", kh, "its LAN address is still pinned")

    def test_a_line_with_no_id_goes_by_its_address(self):
        r = self.forget("--peer-id", "pobs", "--ip", "100.127.0.13")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("obs-1", (self.inv / "mgmt-hosts-mesh.ini").read_text())
        self.assertNotIn("100.127.0.13", (self.kh).read_text())

    def test_another_peer_at_a_line_with_an_id_is_not_taken_by_address(self):
        r = self.forget("--peer-id", "px", "--ip", "100.127.0.11")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("mgmt-a ansible_host=100.127.0.11 netbird_peer_id=pa", (self.inv / "mgmt-hosts-mesh.ini").read_text())
        self.assertIn("100.127.0.11,mgmt-a", (self.kh).read_text(), "the kept line's keys stay")

    def test_the_inventory_edit_is_recorded_as_the_runs_own(self):
        self.assertEqual(self.forget("--peer-id", "pb").returncode, 0)
        rec = json.loads((self.repo / "state/standup-written.json").read_text())
        self.assertIn("ops/ansible/inventory/mgmt-hosts-mesh.ini", rec)

    def test_bad_input_is_refused(self):
        self.assertEqual(self.forget("--peer-id", "x;y").returncode, 2)
        self.assertEqual(self.forget("--peer-id", "pa", "--ip", "1.2.3.4;rm").returncode, 2)

    def test_every_checkout_side_peer_delete_forgets_the_peer(self):
        # Each NetBird peer delete run from a checkout is followed by the forget,
        # so no inventory line or host key outlives its peer.
        for rel in ("ops/scripts/lifecycle-sweep.py", "ops/scripts/rosenpass_revoke_and_reinvite.py"):
            lines = (ROOT / rel).read_text().splitlines()
            deletes = [i for i, ln in enumerate(lines) if '"/api/peers/"' in ln and '"DELETE"' in ln]
            self.assertTrue(deletes, rel)
            for i in deletes:
                self.assertIn("forget_peer_records(", lines[i + 1], f"{rel}:{i + 1}")


if __name__ == "__main__":
    unittest.main()
