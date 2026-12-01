"""mesh-peer-check.py resolves each mesh inventory line's NetBird peer id to the
live address and refuses a run when the peer is gone or has moved; the mesh
record writes the id on the line (standup-mesh-record.py --peer-ids)."""
import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CHECK = ROOT / "ops/scripts/mesh-peer-check.py"
INV = "[zagros_hosts]\nmgmt-a ansible_host=100.127.0.11 netbird_peer_id=pa\nmgmt-b ansible_host=100.127.0.12 netbird_peer_id=pb\nold ansible_host=100.127.0.13\n"


class Check(unittest.TestCase):
    def setUp(self):
        self._t = tempfile.TemporaryDirectory()
        self.d = Path(self._t.name)
        (self.d / "mesh.ini").write_text(INV)

    def tearDown(self):
        self._t.cleanup()

    def run_check(self, peers):
        (self.d / "peers.json").write_text(json.dumps(peers))
        return subprocess.run([sys.executable, str(CHECK), str(self.d / "mesh.ini"), "--peers", str(self.d / "peers.json")],
                              capture_output=True, text=True, timeout=30)

    def test_live_peers_at_their_addresses_pass(self):
        r = self.run_check([{"id": "pa", "ip": "100.127.0.11"}, {"id": "pb", "ip": "100.127.0.12"}])
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("old [zagros_hosts] 100.127.0.13: no netbird_peer_id on its line; not judged", r.stdout)

    def test_a_peer_gone_and_its_address_held_by_another_is_refused(self):
        r = self.run_check([{"id": "pa", "ip": "100.127.0.11"}, {"id": "px", "ip": "100.127.0.12"}])
        self.assertEqual(r.returncode, 1)
        self.assertIn("GB-461: mgmt-b: its peer pb is not in the account any more, and 100.127.0.12 may belong to another", r.stderr)
        # A peer deleted away from the checkout: the refusal names the forget step.
        self.assertIn("forget it: python3 ops/scripts/forget-peer-records.py --peer-id pb --ip 100.127.0.12", r.stderr)

    def test_a_peer_that_moved_is_refused_naming_the_holder(self):
        r = self.run_check([{"id": "pa", "ip": "100.127.0.21"}, {"id": "px", "ip": "100.127.0.11"}, {"id": "pb", "ip": "100.127.0.12"}])
        self.assertEqual(r.returncode, 1)
        self.assertIn("mgmt-a: its peer pa is at 100.127.0.21 now, not 100.127.0.11, which peer px holds", r.stderr)

    def test_unreadable_peers_never_pass(self):
        (self.d / "peers.json").write_text("not json")
        r = subprocess.run([sys.executable, str(CHECK), str(self.d / "mesh.ini"), "--peers", str(self.d / "peers.json")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)
        r = subprocess.run([sys.executable, str(CHECK), str(self.d / "mesh.ini"), "--api", "https://mesh.zagros.example.org"],
                           capture_output=True, text=True, env={"PATH": "/usr/bin:/bin"})
        self.assertEqual(r.returncode, 2, "no token: never a pass")


class Preflight(unittest.TestCase):
    """The form ansible-preflight.sh runs: each site's peers, read with that
    site's own token; a missing token names the variable, an unreachable API is
    a refusal (exit 2), and no token is ever printed."""

    def setUp(self):
        self._t = tempfile.TemporaryDirectory()
        self.repo = Path(self._t.name)
        inv = self.repo / "ops/ansible/inventory"
        inv.mkdir(parents=True)
        (inv / "mgmt-hosts-mesh.ini").write_text(INV)
        gv = self.repo / "ops/ansible/group_vars/zagros_hosts"
        gv.mkdir(parents=True)
        (gv / "vars.yml").write_text("site_id: zagros\npublic_mgmt_fqdn: mesh.zagros.invalid\n")

    def tearDown(self):
        self._t.cleanup()

    def run_sites(self, env, *extra):
        base = {k: v for k, v in __import__("os").environ.items() if not k.endswith("_NB_API_TOKEN") and k != "GOAT_DEPLOY_OFFLINE"}
        base["GOAT_STANDUP_STATE_DIR"] = str(self.repo / "state")
        base.update(env)
        return subprocess.run([sys.executable, str(CHECK), str(self.repo / "ops/ansible/inventory/mgmt-hosts-mesh.ini"), "--sites", "--repo", str(self.repo), *extra],
                              capture_output=True, text=True, env=base, timeout=60)

    def last_map(self, peers):
        f = self.repo / "state/mesh-peer-map/zagros.json"
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(json.dumps({"at": "2026-11-30T00:00:00Z", "peers": peers}))

    def test_an_islanded_run_with_no_last_map_runs_on_the_pin_with_a_warning(self):
        for env, extra in (({}, ("--offline",)), ({"GOAT_DEPLOY_OFFLINE": "1"}, ())):
            with self.subTest(env=env):
                r = self.run_sites(env, *extra)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("islanded run: zagros has no last peer map", r.stderr)

    def test_an_islanded_run_is_judged_against_the_last_map(self):
        self.last_map([{"id": "pa", "ip": "100.127.0.11"}, {"id": "pc", "ip": "100.127.0.12"}])
        r = self.run_sites({}, "--offline")
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("judged against its last peer map, from 2026-11-30T00:00:00Z", r.stderr)
        self.assertIn("GB-461: mgmt-b: its peer pb is not in the last peer map (from 2026-11-30T00:00:00Z), and 100.127.0.12 is peer pc's there", r.stderr)

    def test_an_islanded_run_warns_for_a_peer_recorded_after_the_last_map(self):
        # pb is not in the map, and nothing there holds its address: it may have
        # enrolled since the map was kept, so the run goes on the pin alone.
        self.last_map([{"id": "pa", "ip": "100.127.0.11"}])
        r = self.run_sites({}, "--offline")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("mgmt-b [zagros_hosts] 100.127.0.12: peer pb is not in the last peer map", r.stderr)

    def test_a_limit_judges_only_the_lines_it_names(self):
        self.last_map([{"id": "pa", "ip": "100.127.0.11"}, {"id": "pc", "ip": "100.127.0.12"}])
        self.assertEqual(self.run_sites({}, "--offline", "--limit", "mgmt-a").returncode, 0)
        self.assertEqual(self.run_sites({}, "--offline", "--limit", "all:!mgmt-b").returncode, 0)
        # mgmt-b is named, or the pattern names a group this file does not show
        # (a parent group): every line is judged.
        for lim in ("mgmt-b", "mgmt-*", "zagros_hosts", "zagros", "@hosts.txt"):
            with self.subTest(limit=lim):
                self.assertEqual(self.run_sites({}, "--offline", "--limit", lim).returncode, 1)

    def test_the_last_map_is_what_the_api_answered(self):
        spec = importlib.util.spec_from_file_location("mesh_peer_check", CHECK)
        m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(m)
        import os
        os.environ["GOAT_STANDUP_STATE_DIR"] = str(self.repo / "state")
        try:
            m.keep_map(str(self.repo), "zagros", [{"id": "pa", "ip": "100.127.0.11/32", "name": "x"}])
            at, peers = m.last_map(str(self.repo), "zagros")
        finally:
            del os.environ["GOAT_STANDUP_STATE_DIR"]
        self.assertTrue(at)
        self.assertEqual(peers, [{"id": "pa", "ip": "100.127.0.11/32"}])

    def test_a_missing_token_names_the_variable(self):
        r = self.run_sites({})
        self.assertEqual(r.returncode, 1)
        self.assertIn("ZAGROS_NB_API_TOKEN is not set", r.stderr)
        self.assertIn("GB-461", r.stderr)

    def test_an_unreachable_api_is_a_refusal_and_the_token_is_never_printed(self):
        r = self.run_sites({"ZAGROS_NB_API_TOKEN": "fixture-token-not-a-secret"})
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("did not answer", r.stderr)
        self.assertNotIn("fixture-token-not-a-secret", r.stdout + r.stderr)

    def test_an_inventory_with_no_peer_ids_needs_no_token(self):
        (self.repo / "ops/ansible/inventory/mgmt-hosts-mesh.ini").write_text("[zagros_hosts]\nmgmt-a ansible_host=100.127.0.11\n")
        self.assertEqual(self.run_sites({}).returncode, 0)


class PreflightArgs(unittest.TestCase):
    """ansible-preflight.sh's goat_mesh_peer_check, run alone with a stand-in
    check: every inventory form reaches the check, a named mesh inventory that
    is not there refuses, and it runs before the staleness bypass."""

    def setUp(self):
        self._t = tempfile.TemporaryDirectory()
        self.d = Path(self._t.name)
        src = (ROOT / "ops/scripts/ansible-preflight.sh").read_text()
        start = src.index("goat_mesh_peer_check() {")
        body = src[start:src.index("\n}\n", start) + 3]
        (self.d / "ops/scripts").mkdir(parents=True)
        (self.d / "ops/scripts/mesh-peer-check.py").write_text("import sys\nprint('CHECKED ' + ' '.join(sys.argv[1:]))\nsys.exit(7)\n")
        (self.d / "fn.sh").write_text("REPO_ROOT=" + str(self.d) + "\n" + body + "\ngoat_mesh_peer_check \"$@\"\n")
        inv = self.d / "inv"
        inv.mkdir()
        (inv / "mgmt-hosts-mesh.ini").write_text(INV)
        (inv / "mgmt-hosts.ini").write_text("[zagros_hosts]\nmgmt-a\n")

    def tearDown(self):
        self._t.cleanup()

    def run_fn(self, *args, env=None):
        e = {"PATH": "/usr/bin:/bin"}
        e.update(env or {})
        return subprocess.run(["bash", str(self.d / "fn.sh"), *args], capture_output=True, text=True, cwd=self.d, env=e, timeout=30)

    def test_every_inventory_form_reaches_the_check(self):
        for args in (["-i", "inv/mgmt-hosts-mesh.ini"], ["-iinv/mgmt-hosts-mesh.ini"], ["--inventory=inv/mgmt-hosts-mesh.ini"],
                     ["--inventory", "inv/mgmt-hosts-mesh.ini"], ["-i", "inv/mgmt-hosts.ini,inv/mgmt-hosts-mesh.ini"], ["-i", "inv/"]):
            with self.subTest(args=args):
                r = self.run_fn(*args, "x.yml")
                self.assertEqual(r.returncode, 7, r.stdout + r.stderr)
                self.assertIn("CHECKED", r.stderr)
        r = self.run_fn("x.yml", env={"ANSIBLE_INVENTORY": "inv/mgmt-hosts-mesh.ini"})
        self.assertEqual(r.returncode, 7)

    def test_the_plays_limit_reaches_the_check(self):
        for args in (["-l", "mgmt-a"], ["--limit", "mgmt-a"], ["--limit=mgmt-a"], ["-lmgmt-a"]):
            with self.subTest(args=args):
                r = self.run_fn("-i", "inv/mgmt-hosts-mesh.ini", *args, "x.yml")
                self.assertIn("--limit mgmt-a", r.stderr)
        self.assertNotIn("--limit", self.run_fn("-i", "inv/mgmt-hosts-mesh.ini", "x.yml").stderr)

    def test_a_named_mesh_inventory_that_is_missing_refuses(self):
        r = self.run_fn("-i", "inv/nope/mgmt-hosts-mesh.ini", "x.yml")
        self.assertEqual(r.returncode, 1)
        self.assertIn("is named and is not there", r.stderr)

    def test_no_peer_ids_needs_no_check_and_the_bypass_comes_after(self):
        self.assertEqual(self.run_fn("-i", "inv/mgmt-hosts.ini", "x.yml").returncode, 0)
        src = (ROOT / "ops/scripts/ansible-preflight.sh").read_text()
        self.assertLess(src.index('goat_mesh_peer_check "$@" || exit $?'), src.index('if [ "${GOAT_SKIP_ANSIBLE_PREFLIGHT:-}" = "1" ]'))


class Record(unittest.TestCase):
    def test_the_mesh_record_writes_the_peer_id_on_the_line(self):
        spec = importlib.util.spec_from_file_location("smr", ROOT / "ops/scripts/standup-mesh-record.py")
        m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(m)
        text, st = m.set_line_var("[g]\nh1 ansible_host=100.127.0.11\n", "g", "h1", "netbird_peer_id", "pa")
        self.assertEqual((text, st), ("[g]\nh1 ansible_host=100.127.0.11 netbird_peer_id=pa\n", "set"))
        text, st = m.set_line_var(text, "g", "h1", "netbird_peer_id", "pa")
        self.assertEqual(st, "same")
        text, st = m.set_line_var(text, "g", "h1", "netbird_peer_id", "pz")
        self.assertIn("netbird_peer_id=pz", text)

    def test_the_peer_ids_beside_the_ip_file_are_recorded_on_the_mesh_line(self):
        import shutil
        with tempfile.TemporaryDirectory() as t:
            repo = Path(t)
            (repo / "ops/scripts").mkdir(parents=True)
            shutil.copy(ROOT / "ops/scripts/inventory-hosts.py", repo / "ops/scripts/")
            inv = repo / "ops/ansible/inventory"
            inv.mkdir(parents=True)
            (inv / "mgmt-hosts.ini").write_text("[zagros_b_obs_hosts]\nobs-1 ansible_host=192.0.2.5\n")
            (inv / "mgmt-hosts-mesh.ini").write_text("[zagros_b_obs_hosts]\nobs-1 ansible_host=100.127.0.40\n")
            ips = repo / "state-mesh-ips.json"
            ips.write_text(json.dumps({"obs-1": "100.127.0.41"}))
            (repo / "state-mesh-ips-peer-ids.json").write_text(json.dumps({"obs-1": "pobs"}))
            r = subprocess.run([sys.executable, str(ROOT / "ops/scripts/standup-mesh-record.py"), "zagros-b", "--ips", str(ips),
                                "--group", "zagros_b_obs_hosts", "--no-mint", "--repo", str(repo)], capture_output=True, text=True, timeout=60)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertIn("obs-1 ansible_host=100.127.0.41 netbird_peer_id=pobs", (inv / "mgmt-hosts-mesh.ini").read_text())


if __name__ == "__main__":
    unittest.main()
