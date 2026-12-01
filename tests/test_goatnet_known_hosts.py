"""goatnet-known-hosts.py records a machine's SSH host keys under its names and
never replaces a different one (GB-457); forget removes them; check reads them.
All keys are synthetic."""
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "ops/scripts/goatnet-known-hosts.py"
ED_A = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFixtureKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA root@a"  # opsec-allow: synthetic fixture key, not a machine's
ED_B = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFixtureKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB root@b"  # opsec-allow: synthetic fixture key, not a machine's
EC_A = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYFixtureA root@a"


def run(*args, stdin="", goatnet="zagros"):
    env = {k: v for k, v in os.environ.items() if k not in ("GOAT_GOATNET", "GOAT_LAB_SSH")}
    if goatnet:
        env["GOAT_GOATNET"] = goatnet
    return subprocess.run([sys.executable, str(SCRIPT), *args], input=stdin, capture_output=True, text=True, timeout=30, env=env)



class KnownHosts(unittest.TestCase):
    def setUp(self):
        self._t = tempfile.TemporaryDirectory()
        # A goatnet's own file: <overlay>/inventory/<goatnet>/known_hosts.
        self.f = Path(self._t.name) / "inventory" / "zagros" / "known_hosts"

    def tearDown(self):
        self._t.cleanup()

    def test_record_writes_every_name_and_is_idempotent(self):
        r = run("record", str(self.f), "100.127.0.31", "node-x", stdin=ED_A + "\n" + EC_A + "\n")
        self.assertEqual(r.returncode, 0, r.stderr)
        text = self.f.read_text()
        self.assertIn("100.127.0.31,node-x ssh-ed25519 ", text)
        self.assertIn("100.127.0.31,node-x ecdsa-sha2-nistp256 ", text)
        self.assertEqual(stat.S_IMODE(os.stat(self.f).st_mode), 0o644)
        r = run("record", str(self.f), "100.127.0.31", "node-x", stdin=ED_A + "\n" + EC_A + "\n")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.f.read_text(), text, "a second record of the same keys changes nothing")
        self.assertEqual(run("check", str(self.f), "100.127.0.31", "node-x").returncode, 0)

    def test_a_different_key_at_a_recorded_name_is_refused_and_nothing_changes(self):
        run("record", str(self.f), "100.127.0.31", "node-x", stdin=ED_A)
        before = self.f.read_text()
        # Another machine now answers at the recorded address.
        r = run("record", str(self.f), "100.127.0.31", "node-y", stdin=ED_B)
        self.assertEqual(r.returncode, 3, r.stdout + r.stderr)
        self.assertIn("GB-457: 100.127.0.31 (ssh-ed25519) already holds a different host key", r.stderr)
        self.assertEqual(self.f.read_text(), before)
        # Forgotten on purpose, then recorded.
        self.assertEqual(run("forget", str(self.f), "100.127.0.31", "node-x").returncode, 0)
        self.assertNotIn("100.127.0.31", self.f.read_text())
        self.assertEqual(run("record", str(self.f), "100.127.0.31", "node-y", stdin=ED_B).returncode, 0)

    def test_check_names_what_is_missing(self):
        run("record", str(self.f), "100.127.0.31", stdin=ED_A)
        r = run("check", str(self.f), "100.127.0.31", "100.127.0.32")
        self.assertEqual(r.returncode, 1)
        self.assertIn("no host key recorded for 100.127.0.32", r.stdout)

    def test_usage_and_bad_input_are_refused(self):
        self.assertEqual(run("record", str(self.f), "100.127.0.31", stdin="not a key\n").returncode, 2)
        self.assertEqual(run("record", str(self.f), "bad name;x", stdin=ED_A).returncode, 2)
        self.assertEqual(run("nope", str(self.f), "a").returncode, 2)
        self.assertFalse(self.f.exists(), "nothing written")

    def test_a_hashed_entry_is_refused_and_comments_are_kept(self):
        self.f.parent.mkdir(parents=True)
        self.f.write_text("# kept\n")
        self.assertEqual(run("record", str(self.f), "100.127.0.31", stdin=ED_A).returncode, 0)
        self.assertTrue(self.f.read_text().startswith("# kept\n"))
        self.f.write_text("# kept\n|1|abc=|def= ssh-ed25519 AAAAhashed\n")
        r = run("record", str(self.f), "100.127.0.31", stdin=ED_A)
        self.assertEqual(r.returncode, 3)
        self.assertIn("hashed entry", r.stderr)

    def test_a_key_of_another_type_under_a_pinned_name_is_refused(self):
        # The pin covers the name, not one key type: another machine answering
        # with only an ECDSA key is refused, and so is the same key beside another
        # type; there is no way to add a type to a pinned name.
        run("record", str(self.f), "100.127.0.31", "node-x", stdin=ED_A)
        before = self.f.read_text()
        for offered in (EC_A, ED_A + "\n" + EC_A):
            r = run("record", str(self.f), "100.127.0.31", "node-x", stdin=offered)
            self.assertEqual(r.returncode, 3, r.stdout)
            self.assertIn("GB-457: 100.127.0.31 (ecdsa-sha2-nistp256)", r.stderr)
            self.assertEqual(self.f.read_text(), before)
        r = run("record", "--add-types", str(self.f), "100.127.0.31", stdin=ED_A + "\n" + EC_A)
        self.assertEqual(r.returncode, 2, "there is no --add-types: it is refused as a file name")

    def test_keys_prints_what_one_name_holds(self):
        run("record", str(self.f), "192.0.2.31", "node-x", stdin=ED_A + "\n" + EC_A)
        run("record", str(self.f), "192.0.2.32", stdin=ED_B)
        r = run("keys", str(self.f), "192.0.2.31")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(sorted(r.stdout.splitlines()), sorted(" ".join(k.split()[:2]) for k in (ED_A, EC_A)))
        self.assertEqual(run("keys", str(self.f), "192.0.2.33").returncode, 1)
        self.assertEqual(run("keys", str(self.f), "192.0.2.31", "node-x").returncode, 2, "one name")

    def test_a_symlinked_file_is_judged_by_what_it_resolves_to(self):
        # A link to the same goatnet's file elsewhere is written through.
        real = Path(self._t.name) / "elsewhere" / "inventory" / "zagros" / "known_hosts"
        real.parent.mkdir(parents=True)
        real.write_text("")
        self.f.parent.mkdir(parents=True)
        self.f.symlink_to(real)
        self.assertEqual(run("record", str(self.f), "100.127.0.31", stdin=ED_A).returncode, 0)
        self.assertTrue(self.f.is_symlink())
        self.assertIn("100.127.0.31", real.read_text())
        # A link named for zagros that resolves to another goatnet's file, or to a
        # file that is no goatnet's, is refused.
        for target in (Path(self._t.name) / "o2" / "inventory" / "beta" / "known_hosts", Path(self._t.name) / "plain_known_hosts"):
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text("")
            self.f.unlink()
            self.f.symlink_to(target)
            self.assertEqual(run("record", str(self.f), "100.127.0.32", stdin=ED_B).returncode, 2, target)
            self.assertEqual(target.read_text(), "", target)

    def test_the_host_preflight_never_takes_a_mesh_address_or_a_known_name_on_first_use(self):
        import importlib.util, os as _os
        run("record", str(self.f), "192.0.2.5", stdin=ED_A)
        _os.environ["GOAT_KNOWN_HOSTS"] = str(self.f)
        _os.environ["GOAT_GOATNET"] = "zagros"
        try:
            spec = importlib.util.spec_from_file_location("shp", SCRIPT.parents[0] / "standup-host-preflight.py")
            m = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(m)
            m.KNOWN_HOSTS = m._known_hosts()
            self.assertEqual(m.first_contact_policy("100.127.0.31"), "yes", "a mesh address")
            self.assertEqual(m.first_contact_policy("192.0.2.5"), "yes", "a name already recorded")
            self.assertEqual(m.first_contact_policy("192.0.2.6"), "accept-new", "the site's first contact")
        finally:
            del _os.environ["GOAT_KNOWN_HOSTS"]
            del _os.environ["GOAT_GOATNET"]

    def test_a_goatcore_checkout_never_commits_a_known_hosts_file(self):
        # Deployment data: ignored, so `git add` of the whole tree never takes it.
        repo = SCRIPT.parents[2]
        for rel in ("ops/ansible/inventory/known_hosts", "ops/ansible/inventory/zagros.known_hosts",
                    "ops/ansible/inventory/zagros/known_hosts", "inventory/zagros/known_hosts"):
            r = subprocess.run(["git", "-C", str(repo), "check-ignore", "-q", rel], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"{rel} is not ignored")
        tracked = subprocess.run(["git", "-C", str(repo), "ls-files", "ops/ansible/inventory/", "inventory/"], capture_output=True, text=True).stdout.split()
        self.assertFalse([f for f in tracked if f.endswith("known_hosts")], tracked)

    def test_a_probe_through_a_door_checks_the_machine_by_its_name(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location("rung_health", SCRIPT.parents[2] / "ops/release/rung-health.py")
        m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(m)
        os.environ["GOAT_KNOWN_HOSTS"] = str(self.f)
        os.environ["GOAT_GOATNET"] = "zagros"
        self.addCleanup(os.environ.pop, "GOAT_KNOWN_HOSTS", None)
        self.addCleanup(os.environ.pop, "GOAT_GOATNET", None)
        cmd = m.ssh_base(12203, "mgmt-zagros-01-a")
        joined = " ".join(cmd)
        self.assertIn("StrictHostKeyChecking=yes", joined)
        self.assertIn("HostKeyAlias=mgmt-zagros-01-a", joined)
        self.assertNotIn("StrictHostKeyChecking=no", joined)
        self.assertNotIn("UserKnownHostsFile=/dev/null", joined)
        with self.assertRaises(ValueError):
            m.ssh_base(12203)

    def test_the_string_form_splits_back_into_the_same_options(self):
        lib = SCRIPT.parent / "lib/goat-known-hosts.sh"
        spaced = Path(self._t.name) / "a-dir" / "inventory" / "zagros" / "known_hosts"
        out = subprocess.run(["bash", "-c", '. "$1"; eval "set -- $GOAT_HOSTKEY_STR"; printf "%s\\n" "$@"; echo --; printf "%s\\n" "${GOAT_HOSTKEY_OPTS[@]}"', "_", str(lib)],
                             env={**os.environ, "GOAT_KNOWN_HOSTS": str(spaced), "GOAT_GOATNET": "zagros"}, capture_output=True, text=True, timeout=30).stdout
        evald, arr = out.split("--\n")
        self.assertEqual(evald, arr)
        self.assertIn(f"UserKnownHostsFile={spaced}\n", arr)
        # Nothing but the file vouches for a key: no KnownHostsCommand from the
        # operator's config, no DNS, and no key the server offers is added.
        for o in ("KnownHostsCommand=none", "VerifyHostKeyDNS=no", "UpdateHostKeys=no"):
            self.assertIn(o + "\n", arr)
        cfg = (SCRIPT.parents[1] / "ansible/ansible.cfg").read_text()
        py = (SCRIPT.parent / "lib/goat_known_hosts.py").read_text()
        for o in ("KnownHostsCommand=none", "VerifyHostKeyDNS=no", "UpdateHostKeys=no"):
            self.assertIn("-o " + o, cfg)
            self.assertIn(f'"{o}"', py)

    def test_backup_restore_and_the_relay_check_the_host_key(self):
        ops = SCRIPT.parents[1]
        for f in ("backup.sh", "restore.sh", "relay/deploy-relay.sh"):
            text = (ops / f).read_text()
            self.assertNotIn("StrictHostKeyChecking=no", text, f)
            self.assertIn("scripts/lib/goat-known-hosts.sh", text, f)
            for line in text.splitlines():
                if ("ssh " in line or "scp " in line) and "-o ConnectTimeout" in line and not line.lstrip().startswith("#"):
                    self.assertIn("GOAT_HOSTKEY_", line, f"{f}: {line}")


LIB = SCRIPT.parent / "lib"
BAD = {"/o/inventory/zagros/deeper/known_hosts": "not a goatnet's known_hosts", "": "is not set", "inventory/zagros/known_hosts": "a relative path", "/o/zagros/known_hosts": "not a goatnet's known_hosts",
       "/o/inventory/../known_hosts": "not a goatnet's known_hosts", "/inventory/zagros/known_hosts": "not a goatnet's known_hosts",
       "/o d/inventory/zagros/known_hosts": "holds a space"}


class OneFilePerGoatnet(unittest.TestCase):
    """GOAT_KNOWN_HOSTS names one goatnet's file by its absolute path; a run
    refuses an unset, relative or misshapen one, or another goatnet's (GB-457).
    The Python and shell helpers hold the same rule."""

    def py(self, env):
        e = {k: v for k, v in os.environ.items() if k not in ("GOAT_KNOWN_HOSTS", "GOAT_GOATNET", "GOAT_LAB_SSH")}
        e.update(env)
        return subprocess.run([sys.executable, str(LIB / "goat_known_hosts.py"), "check"], env=e, capture_output=True, text=True, timeout=30)

    def sh(self, env):
        e = {k: v for k, v in os.environ.items() if k not in ("GOAT_KNOWN_HOSTS", "GOAT_GOATNET", "GOAT_LAB_SSH")}
        e.update(env)
        return subprocess.run(["bash", "-c", '. "$1"; echo "$GOAT_KNOWN_HOSTS"', "_", str(LIB / "goat-known-hosts.sh")], env=e, capture_output=True, text=True, timeout=30)

    def test_a_goatnets_absolute_file_is_used(self):
        good = "/o/inventory/zagros/known_hosts"
        for run_ in (self.py, self.sh):
            r = run_({"GOAT_KNOWN_HOSTS": good, "GOAT_GOATNET": "zagros"})
            self.assertEqual((r.returncode, r.stdout.strip()), (0, good), r.stderr)

    def test_a_run_whose_goatnet_is_not_known_is_refused(self):
        for run_ in (self.py, self.sh):
            r = run_({"GOAT_KNOWN_HOSTS": "/o/inventory/zagros/known_hosts"})
            self.assertEqual(r.returncode, 1)
            self.assertIn("this run's goatnet is not known", r.stderr)

    def test_an_unset_relative_or_misshapen_file_is_refused(self):
        for value, why in BAD.items():
            for run_ in (self.py, self.sh):
                with self.subTest(value=value, helper=run_.__name__):
                    r = run_({"GOAT_KNOWN_HOSTS": value})
                    self.assertEqual(r.returncode, 1)
                    self.assertIn("GB-457", r.stderr)
                    self.assertIn(why, r.stderr)

    def test_another_goatnets_file_is_refused(self):
        for run_ in (self.py, self.sh):
            r = run_({"GOAT_KNOWN_HOSTS": "/o/inventory/zagros/known_hosts", "GOAT_GOATNET": "beta"})
            self.assertEqual(r.returncode, 1)
            self.assertIn("goatnet zagros's known_hosts, and this run is for beta", r.stderr)

    def test_a_lab_never_skips_the_checks_of_a_goatnets_own_file(self):
        for run_ in (self.py, self.sh):
            r = run_({"GOAT_LAB_SSH": "1", "GOAT_KNOWN_HOSTS": "/o/inventory/zagros/known_hosts", "GOAT_GOATNET": "beta"})
            self.assertEqual(r.returncode, 1, run_.__name__)
            self.assertIn("goatnet zagros's known_hosts, and this run is for beta", r.stderr)
            r = run_({"GOAT_LAB_SSH": "1", "GOAT_KNOWN_HOSTS": "/lab/kh"})
            self.assertEqual((r.returncode, r.stdout.strip()), (0, "/lab/kh"), r.stderr)

    def test_a_lab_may_leave_it_unset(self):
        for run_ in (self.py, self.sh):
            r = run_({"GOAT_LAB_SSH": "1"})
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue(r.stdout.strip().endswith("ops/ansible/inventory/known_hosts"))

    def test_the_plays_read_the_same_absolute_file(self):
        cfg = (SCRIPT.parents[1] / "ansible/ansible.cfg").read_text()
        self.assertIn("-o UserKnownHostsFile=${GOAT_KNOWN_HOSTS} ", cfg)
        self.assertNotIn("UserKnownHostsFile=inventory/", cfg)

    def test_only_a_goatnets_own_file_is_written(self):
        with tempfile.TemporaryDirectory() as d:
            e = {k: v for k, v in os.environ.items() if k != "GOAT_LAB_SSH"}
            other = Path(d) / "known_hosts"
            r = subprocess.run([sys.executable, str(SCRIPT), "record", str(other), "192.0.2.5"], input=ED_A, env=e,
                               capture_output=True, text=True, timeout=30)
            self.assertEqual(r.returncode, 2)
            self.assertIn("not a goatnet's known_hosts", r.stderr)
            self.assertFalse(other.exists())


if __name__ == "__main__":
    unittest.main()
