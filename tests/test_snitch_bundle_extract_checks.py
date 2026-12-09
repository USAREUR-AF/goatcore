"""The snitch-bundle role installs bundle-extract on the Go Cryptographic Module and checks it twice.

tasks/bundle-extract.yml builds the helper on the controller with GOFIPS140 and refuses a build whose
`go version -m` lacks the module setting or fips140=only; Linux.yml and Darwin.yml include it only when
snitch_probe_key_inventory is empty and run the installed path. The key step logs nothing (its stdout is the
key); the task right after it fails unless it exited 0 and its start line names module v1.0.0, enabled and
enforced, and shows its stderr when it does. An edit that drops one of these fails here.

bundle-extract reads no field unless the bundle verifies against --ca-pubkey. The role derives that CA's public
key from goat_ca_id (ops/enrollment/public-keys/<goat_ca_id>.pem), refuses the run in tasks/ca-trust-anchor.yml
before it changes the host when goat_ca_id is unset or the file is missing, installs it, and passes it.
"""
import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
ROLE = ROOT / "ops/ansible/roles/snitch-bundle/tasks"
FIPSMODE = ROOT / "ops/enrollment/internal/fipsmode/fipsmode.go"
MODULE = "v1.0.0-c2097c7c"
START_LINE = "Go Cryptographic Module v1.0.0 (GOFIPS140=v1.0.0-c2097c7c), fips140 enabled=true enforced=true"


def tasks(name):
    return yaml.safe_load((ROLE / name).read_text(encoding="utf-8"))


def named(items, prefix):
    found = [t for t in items if str(t.get("name", "")).startswith(prefix)]
    if len(found) != 1:
        raise AssertionError("%d tasks named %r" % (len(found), prefix))
    return found[0]


class BundleExtractBuild(unittest.TestCase):
    def setUp(self):
        self.items = tasks("bundle-extract.yml")

    def test_build_carries_the_module_without_cgo(self):
        build = named(self.items, "Build bundle-extract on the controller")
        self.assertEqual(build["environment"]["GOFIPS140"], MODULE)
        self.assertEqual(build["environment"]["CGO_ENABLED"], "0")
        self.assertEqual(build["delegate_to"], "localhost")
        self.assertIn("./cmd/bundle-extract", build["ansible.builtin.command"]["argv"])

    def test_build_is_refused_without_the_module_setting_and_fips140_only(self):
        check = named(self.items, "Refuse a bundle-extract not built")
        that = " ".join(check["ansible.builtin.assert"]["that"])
        self.assertIn("GOFIPS140=v1\\.0\\.0-c2097c7c", that)
        self.assertIn("fips140=only", that)

    def test_install_path_is_the_one_the_key_step_runs(self):
        install = named(self.items, "Install bundle-extract on the host")
        self.assertEqual(install["ansible.builtin.copy"]["dest"], "/usr/local/bin/bundle-extract")

    def test_ca_trust_anchor_is_installed(self):
        install = named(self.items, "Install the CA trust anchor for bundle-extract")
        self.assertEqual(install["ansible.builtin.copy"]["src"], "{{ snitch_ca_pubkey_src }}")
        self.assertEqual(install["ansible.builtin.copy"]["dest"], "{{ snitch_ca_pubkey_path }}")


class CATrustAnchorIsDerivedAndRequired(unittest.TestCase):
    def test_default_derives_from_goat_ca_id(self):
        defaults = yaml.safe_load((ROLE.parent / "defaults/main.yml").read_text(encoding="utf-8"))
        self.assertEqual(defaults["snitch_ca_pubkey_src"],
                         "{{ playbook_dir }}/../enrollment/public-keys/{{ goat_ca_id }}.pem")

    def test_refusal_runs_before_the_per_os_tasks(self):
        items = tasks("main.yml")
        refuse = named(items, "Refuse a run without the CA trust anchor")
        self.assertEqual(refuse["ansible.builtin.include_tasks"], "ca-trust-anchor.yml")
        self.assertEqual(refuse["when"], "snitch_probe_key_inventory | length == 0")
        self.assertLess(items.index(refuse), items.index(named(items, "Include per-OS install tasks")))

    def _run(self, ca_id, write_key):
        # <tmp>/ansible/play.yml, so the derived source is <tmp>/enrollment/public-keys/<ca_id>.pem.
        tmp = pathlib.Path(self.enterContext(tempfile.TemporaryDirectory()))
        (tmp / "ansible").mkdir()
        keys = tmp / "enrollment/public-keys"
        keys.mkdir(parents=True)
        if write_key:
            (keys / ("%s.pem" % ca_id)).write_text("-----BEGIN PUBLIC KEY-----\n", encoding="utf-8")
        play = tmp / "ansible/play.yml"
        play.write_text(yaml.safe_dump([{
            "hosts": "localhost", "gather_facts": False,
            "tasks": [
                {"ansible.builtin.include_role": {"name": str(ROLE.parent), "tasks_from": "ca-trust-anchor",
                                                   "public": True}},
                {"ansible.builtin.debug": {"msg": "derived={{ snitch_ca_pubkey_src }}"}},
            ],
        }]), encoding="utf-8")
        argv = ["ansible-playbook", "-i", "localhost,", "-c", "local", str(play)]
        if ca_id:
            argv += ["-e", "goat_ca_id=%s" % ca_id]
        env = dict(os.environ, ANSIBLE_NOCOLOR="1", ANSIBLE_RETRY_FILES_ENABLED="0")
        r = subprocess.run(argv, capture_output=True, text=True, timeout=180, env=env)
        return r, tmp

    def _run_gates(self, inventory_key):
        # The role's own gate tasks, as written: main.yml's refusal include and Linux.yml's bundle-extract
        # include (which installs the CA trust anchor), with the role defaults and no goat_ca_id.
        tmp = pathlib.Path(self.enterContext(tempfile.TemporaryDirectory()))
        refuse = dict(named(tasks("main.yml"), "Refuse a run without the CA trust anchor"))
        install = dict(named(tasks("Linux.yml"), "Build and install bundle-extract"))
        for task in (refuse, install):
            task["ansible.builtin.include_tasks"] = str(ROLE / task["ansible.builtin.include_tasks"])
        play = tmp / "play.yml"
        play.write_text(yaml.safe_dump([{
            "hosts": "localhost", "gather_facts": False,
            "vars_files": [str(ROLE.parent / "defaults/main.yml")],
            "tasks": [refuse, install],
        }]), encoding="utf-8")
        # Extra vars: the role defaults load as vars_files here, which outrank play vars.
        extra = tmp / "extra.yml"
        extra.write_text(yaml.safe_dump({"snitch_probe_key_inventory": inventory_key,
                                         "snitch_ca_pubkey_path": str(tmp / "ca.pub")}), encoding="utf-8")
        env = dict(os.environ, ANSIBLE_NOCOLOR="1", ANSIBLE_RETRY_FILES_ENABLED="0")
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-c", "local", "-e", "@%s" % extra, str(play)],
                           capture_output=True, text=True, timeout=180, env=env)
        return r, tmp

    @unittest.skipUnless(shutil.which("ansible-playbook"), "ansible-playbook not installed")
    def test_inventory_key_needs_no_goat_ca_id_and_installs_no_trust_anchor(self):
        r, tmp = self._run_gates("0" * 64)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertFalse((tmp / "ca.pub").exists())

    @unittest.skipUnless(shutil.which("ansible-playbook"), "ansible-playbook not installed")
    def test_bundle_key_without_goat_ca_id_is_refused_before_the_install(self):
        r, tmp = self._run_gates("")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("goat_ca_id is not set for this host", r.stdout)
        self.assertFalse((tmp / "ca.pub").exists())

    @unittest.skipUnless(shutil.which("ansible-playbook"), "ansible-playbook not installed")
    def test_present_key_passes_and_the_path_renders_from_goat_ca_id(self):
        r, tmp = self._run("zagros-ca-2026", True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("derived=%s/ansible/../enrollment/public-keys/zagros-ca-2026.pem" % tmp, r.stdout)

    @unittest.skipUnless(shutil.which("ansible-playbook"), "ansible-playbook not installed")
    def test_missing_key_is_refused_and_named(self):
        r, tmp = self._run("zagros-ca-2026", False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("enrollment/public-keys/zagros-ca-2026.pem not found", r.stdout)
        self.assertNotIn("derived=", r.stdout)

    @unittest.skipUnless(shutil.which("ansible-playbook"), "ansible-playbook not installed")
    def test_unset_goat_ca_id_is_refused(self):
        r, _ = self._run("", False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("goat_ca_id is not set for this host", r.stdout)
        self.assertNotIn("derived=", r.stdout)


class KeyStepChecksTheStartLine(unittest.TestCase):
    def test_start_line_is_the_one_fipsmode_writes(self):
        # Module version and GOFIPS140 fill the two %s; bundle-extract runs fips140=only, so %t prints true.
        self.assertIn("Go Cryptographic Module %s (GOFIPS140=%s), fips140 enabled=true enforced=%t",
                      FIPSMODE.read_text(encoding="utf-8"))

    def _check(self, name, suffix):
        items = tasks(name)
        include = named(items, "Build and install bundle-extract" + suffix)
        self.assertEqual(include["ansible.builtin.include_tasks"], "bundle-extract.yml")
        self.assertEqual(include["when"], "snitch_probe_key_inventory | length == 0")
        extract = named(items, "Extract snitch probe key from offline-enrollment bundle" + suffix)
        self.assertTrue(extract["ansible.builtin.command"]["cmd"].startswith("/usr/local/bin/bundle-extract "))
        # bundle-extract reads no field unless the bundle verifies against the installed CA trust anchor.
        self.assertIn("--ca-pubkey {{ snitch_ca_pubkey_path }} ", extract["ansible.builtin.command"]["cmd"])
        self.assertTrue(extract["no_log"])
        check = named(items, "Check bundle-extract ran on the Go Cryptographic Module" + suffix)
        that = " ".join(check["ansible.builtin.assert"]["that"])
        self.assertIn(START_LINE, that)
        self.assertIn("bundle_extract_result.rc == 0", that)
        self.assertIn("bundle_extract_result.stderr", check["ansible.builtin.assert"]["fail_msg"])
        self.assertFalse(check.get("no_log", False))
        self.assertEqual(check["when"], extract["when"])
        key = named(items, "Set snitch_probe_key_resolved from bundle" + suffix)
        self.assertLess(items.index(include), items.index(extract))
        self.assertEqual(items.index(check), items.index(extract) + 1)
        self.assertLess(items.index(check), items.index(key))

    def test_linux(self):
        self._check("Linux.yml", "")

    def test_darwin(self):
        self._check("Darwin.yml", " (Darwin)")


if __name__ == "__main__":
    unittest.main()
