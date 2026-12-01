"""Offboarding a NetBird peer removes its records: its mesh inventory line
(by peer id, or by address when the line has no id) and its host keys."""
import json
import os
import re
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
            subprocess.run([sys.executable, str(KEYS), "record", str(self.kh), *names], input=ED, text=True, check=True, capture_output=True,
                           env={**os.environ, "GOAT_GOATNET": "zagros"})

    def tearDown(self):
        self._t.cleanup()

    def forget(self, *args, goatnet="zagros"):
        env = {k: v for k, v in os.environ.items() if k not in ("GOAT_LAB_SSH", "GOAT_GOATNET")}
        env["GOAT_KNOWN_HOSTS"] = str(self.kh)
        if goatnet:
            env["GOAT_GOATNET"] = goatnet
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
        subprocess.run([sys.executable, str(KEYS), "record", str(self.kh), "192.0.2.12"], input=ED, text=True, check=True, capture_output=True, env={**os.environ, "GOAT_GOATNET": "zagros"})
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

    def test_every_peer_delete_in_the_tree_forgets_or_says_why_it_has_nothing_to(self):
        # A new way to delete a NetBird peer must be classified here: it removes
        # the machine's records, or the peers it deletes have none.
        why = {
            "crates/goat-cli/src/cmd/admin.rs": "peer cut forgets a machine's records; offboard revoke cuts person peers only",
            "ops/ansible/operator-onboard.yml": "person devices",
            "ops/goat-zenoh-portal/internal/netbirdkeys/netbirdkeys.go": "returns each deleted peer's address to goat machine revoke",
            "ops/mgmt-host-bootstrap/main.go": "runs on the management host: prints the forget command",
            "ops/peer-cleanup.sh": "forgets",
            "ops/scripts/lifecycle-sweep.py": "runs on the management host: prints the forget command for a machine's peer",
            "ops/scripts/peer-attribution.py": "deletes nothing: prints the call for a person to make",
            "ops/scripts/rosenpass_revoke_and_reinvite.py": "person peers, re-invited",
            "ops/validation/probes.py": "the probe's own ephemeral peer",
        }
        # A DELETE (or delete call) with a peers/ path on its line or within three
        # lines of it (a request built over several lines), or delete_peer, or SQL.
        verb = re.compile(r'\bDELETE\b|\.delete\(|\.delete_peer\(')
        path = re.compile(r'peers/|DELETE FROM peers|\.delete_peer\(')
        found = set()
        for top in ("ops", "crates"):
            for f in (ROOT / top).rglob("*"):
                rel = str(f.relative_to(ROOT))
                if not f.is_file() or f.suffix not in (".py", ".sh", ".go", ".rs", ".yml") or f.name.endswith("_test.go") \
                        or "/tests/" in rel or f.name.startswith("test_") or "netbird.rs" in rel:
                    continue
                try:
                    text = f.read_text()
                except UnicodeDecodeError:
                    continue
                lines = [ln for ln in text.splitlines()]
                for i, ln in enumerate(lines):
                    if ln.lstrip().startswith(("//", "#", "///")) or not verb.search(ln):
                        continue
                    near = lines[max(0, i - 3):i + 4]
                    if any(path.search(x) and not x.lstrip().startswith(("//", "#")) for x in near):
                        found.add(rel)
                        break
        self.assertEqual(found, set(why), "classify each peer delete above")
        # goat machine revoke forgets each peer the portal deleted.
        for rel in ("crates/goat-cli/src/cmd/admin.rs", "crates/goat-cli/src/cmd/machine.rs"):
            self.assertIn("ForgetRecords::ready(", (ROOT / rel).read_text(), rel)
        self.assertIn("forget_records", (ROOT / "ops/peer-cleanup.sh").read_text())
        self.assertIn("forgetRecordsHint(", (ROOT / "ops/mgmt-host-bootstrap/main.go").read_text())
        self.assertIn("print(forget_hint(", (ROOT / "ops/scripts/lifecycle-sweep.py").read_text())
        self.assertIn("PeerAddresses", (ROOT / "ops/goat-zenoh-portal/internal/netbirdkeys/netbirdkeys.go").read_text())

    def test_the_freed_address_goes_from_group_vars_and_what_still_names_it_is_listed(self):
        gv = self.repo / "ops/ansible/group_vars/zagros_hosts"
        gv.mkdir(parents=True)
        (gv / "vars.yml").write_text('site_id: zagros\nmesh_ip_a: 100.127.0.11\nmesh_ip_b: "100.127.0.12"  # the pair\nother: 100.127.0.12\n')
        obs = self.repo / "ops/ansible/group_vars/zagros_obs_hosts"
        obs.mkdir(parents=True)
        (obs / "vars.yml").write_text("core_mesh_ip_b: 100.127.0.12\ncore_mesh_ip_a: 100.127.0.11\n")
        man = self.repo / "ops/enrollment/manifests"
        man.mkdir(parents=True)
        (man / "zagros-certs.yaml").write_text("sans:\n  - 100.127.0.12\n  - 100.127.0.121\n")
        r = self.forget("--peer-id", "pb")
        self.assertEqual(r.returncode, 3, r.stdout + r.stderr)
        self.assertEqual((gv / "vars.yml").read_text(), 'site_id: zagros\nmesh_ip_a: 100.127.0.11\nmesh_ip_b: TBD_MESH_IP_B  # the pair\nother: 100.127.0.12\n')
        self.assertEqual((obs / "vars.yml").read_text(), "core_mesh_ip_b: TBD_CORE_MESH_IP_B\ncore_mesh_ip_a: 100.127.0.11\n")
        self.assertIn("still names the freed address: ops/enrollment/manifests/zagros-certs.yaml:2", r.stdout)
        self.assertNotIn("zagros-certs.yaml:3", r.stdout, "another address is not this one")

    def test_only_the_removed_lines_own_site_records_are_blanked(self):
        gv = self.repo / "ops/ansible/group_vars"
        (gv / "zagros_hosts").mkdir(parents=True)
        (gv / "zagros_hosts/vars.yml").write_text("mesh_ip_b: 100.127.0.12\npeering:\n  mesh_ip_b: 100.127.0.12\n")
        (gv / "beta_hosts").mkdir(parents=True)
        (gv / "beta_hosts/vars.yml").write_text("mesh_ip_a: 100.127.0.12\n")
        r = self.forget("--peer-id", "pb")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual((gv / "zagros_hosts/vars.yml").read_text(), "mesh_ip_b: TBD_MESH_IP_B\npeering:\n  mesh_ip_b: 100.127.0.12\n",
                         "a nested record is not the site's own")
        self.assertEqual((gv / "beta_hosts/vars.yml").read_text(), "mesh_ip_a: 100.127.0.12\n", "another site's account may hold the same address")

    def test_nothing_changes_when_the_known_hosts_may_not_be_used(self):
        before = (self.inv / "mgmt-hosts-mesh.ini").read_text()
        r = self.forget("--peer-id", "pb", goatnet="")
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("Nothing was changed", r.stderr)
        self.assertEqual((self.inv / "mgmt-hosts-mesh.ini").read_text(), before)

    def test_a_run_that_stopped_part_way_is_finished_by_running_it_again(self):
        # The known_hosts forget fails (a hashed entry): the mesh line is gone, the
        # address is kept as pending, and the run says so.
        kh_before = self.kh.read_text()
        self.kh.write_text(kh_before + "|1|c2FsdA==|aGFzaA== ssh-ed25519 AAAA\n")
        r = self.forget("--peer-id", "pb")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertNotIn("mgmt-b", (self.inv / "mgmt-hosts-mesh.ini").read_text())
        self.assertIn("100.127.0.12", self.kh.read_text())
        # Fixed, and run again with the same peer id and no address: it finishes.
        self.kh.write_text(kh_before)
        r = self.forget("--peer-id", "pb")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertNotIn("100.127.0.12", self.kh.read_text())
        self.assertFalse(json.loads((self.repo / "state/forget-peer-records-pending.json").read_text()))

    def test_the_check_alone_changes_nothing_and_says_whether_a_forget_could_run(self):
        before = (self.inv / "mgmt-hosts-mesh.ini").read_text()
        self.assertEqual(self.forget("--check").returncode, 0)
        self.assertEqual(self.forget("--check", goatnet="").returncode, 2)
        self.assertEqual((self.inv / "mgmt-hosts-mesh.ini").read_text(), before)
        (self.inv / "mgmt-hosts-mesh.ini").unlink()
        self.assertEqual(self.forget("--check").returncode, 3)

    def test_a_pending_address_recorded_again_since_is_left_alone(self):
        # A run stopped part way leaves .12 pending; then the address is given to
        # another machine, which records it (here as ansible_ssh_host). The retry
        # leaves the new holder's line and records alone and drops the entry.
        kh_before = self.kh.read_text()
        self.kh.write_text(kh_before + "|1|c2FsdA==|aGFzaA== ssh-ed25519 AAAA\n")
        self.assertEqual(self.forget("--peer-id", "pb").returncode, 1)
        self.kh.write_text(kh_before)
        with open(self.inv / "mgmt-hosts-mesh.ini", "a") as f:
            f.write("[zagros_hosts]\nmgmt-c ansible_ssh_host=100.127.0.12 netbird_peer_id=pc\n")
        gv = self.repo / "ops/ansible/group_vars/zagros_hosts"
        gv.mkdir(parents=True)
        (gv / "vars.yml").write_text("mesh_ip_b: 100.127.0.12\n")
        r = self.forget("--peer-id", "pb")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("recorded again since", r.stdout)
        self.assertEqual((gv / "vars.yml").read_text(), "mesh_ip_b: 100.127.0.12\n")
        self.assertIn("100.127.0.12", self.kh.read_text())
        self.assertIn("mgmt-c", (self.inv / "mgmt-hosts-mesh.ini").read_text())
        self.assertNotIn("pb", json.loads((self.repo / "state/forget-peer-records-pending.json").read_text()))

    def test_an_unreadable_pending_record_is_refused_and_nothing_changes(self):
        before = (self.inv / "mgmt-hosts-mesh.ini").read_text()
        (self.repo / "state").mkdir(exist_ok=True)
        for bad in ("{not json", '["a list"]', '{"pb": {"ips": [1]}}'):
            (self.repo / "state/forget-peer-records-pending.json").write_text(bad)
            self.assertNotEqual(self.forget("--check").returncode, 0, "the check before a delete reads it too")
            r = self.forget("--peer-id", "pb")
            self.assertNotEqual(r.returncode, 0, bad)
            self.assertIn("Nothing was changed", r.stderr, bad)
            self.assertEqual((self.inv / "mgmt-hosts-mesh.ini").read_text(), before, bad)

    def test_a_tree_with_no_mesh_inventory_is_refused(self):
        (self.inv / "mgmt-hosts-mesh.ini").unlink()
        r = self.forget("--peer-id", "pb")
        self.assertEqual(r.returncode, 3)
        self.assertIn("does not exist", r.stderr)

if __name__ == "__main__":
    unittest.main()
