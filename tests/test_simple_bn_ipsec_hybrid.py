#!/usr/bin/env python3
"""roles/simple-bn/tasks/ipsec.yml: the gates in front of a hybrid (ML-KEM) IPsec connection.

encryption.ipsec.hybrid preferred or required needs Ubuntu 26.04, strongSwan 6.0.2 or later, the
ML-KEM method in OpenSSL's loaded providers (with simple_bn_fips, in the FIPS provider itself) and
in the running charon. Each gate is taken from the role's task file and evaluated by
ansible-playbook on localhost with the facts and command output a host would give; the refusals
name keys and versions, never a value read from the environment.

Run: python3 -m pytest tests/test_simple_bn_ipsec_hybrid.py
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
ROLE = ROOT / "ops/ansible/roles/simple-bn"
TASKS = yaml.safe_load((ROLE / "tasks/ipsec.yml").read_text())
DEFAULTS = yaml.safe_load((ROLE / "defaults/main.yml").read_text())

# `openssl list -kem-algorithms` on Ubuntu 26.04 (OpenSSL 3.5.5), and under a FIPS configuration
# whose provider has ML-KEM; a provider without it lists only the classical methods.
KEMS_DEFAULT = """\
  { 1.2.840.10045.2.1, EC, id-ecPublicKey } @ default
  { 2.16.840.1.101.3.4.4.2, id-alg-ml-kem-768, ML-KEM-768, MLKEM768 } @ default
  { 2.16.840.1.101.3.4.4.3, id-alg-ml-kem-1024, ML-KEM-1024, MLKEM1024 } @ default
"""
KEMS_FIPS = KEMS_DEFAULT.replace("@ default", "@ fips")
KEMS_CLASSICAL = "  { 1.2.840.10045.2.1, EC, id-ecPublicKey } @ fips\n"


def task(name_part):
    for t in TASKS:
        if name_part in t.get("name", ""):
            return t
        for b in t.get("block", []):
            if name_part in b.get("name", ""):
                return dict(b, vars=dict(t.get("vars", {}), **b.get("vars", {})))
    raise KeyError(name_part)


GATES = {
    "release": task("hybrid - a release whose strongSwan negotiates ML-KEM"),
    "version": task("hybrid - strongSwan is recent enough"),
    "kem": task("hybrid - refuse without the ML-KEM method"),
    "charon": task("hybrid - refuse when charon cannot use ML-KEM"),
}


@unittest.skipUnless(shutil.which("ansible-playbook"), "needs ansible-playbook (CI installs ansible-core)")
class HybridGates(unittest.TestCase):
    def run_gate(self, gate, **hostvars):
        t = GATES[gate]
        a = t["ansible.builtin.assert"]
        conf = {"hybrid": "required", "hybrid_kem": hostvars.pop("kem", "mlkem768")}
        v = {k: DEFAULTS[k] for k in ("simple_bn_ipsec_hybrid_releases", "simple_bn_ipsec_hybrid_min_strongswan")}
        v.update(simple_bn_fips=False, simple_bn_fips_openssl_conf="/etc/simple-bn/openssl-fips.cnf",
                 _sbn_ipsec={"conf": conf})
        v.update(hostvars)
        play = [{"hosts": "localhost", "gather_facts": False, "vars": v,
                 "tasks": [{"name": "gate", "ansible.builtin.assert": a, "vars": t.get("vars", {}),
                            "when": t.get("when", True)}]}]
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "play.yml")
            with open(p, "w") as f:
                yaml.safe_dump(play, f)
            env = dict(os.environ, ANSIBLE_STDOUT_CALLBACK="json", ANSIBLE_LOCALHOST_WARNING="false",
                       ANSIBLE_INVENTORY_UNPARSED_WARNING="false")
            r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-c", "local", p],
                               capture_output=True, text=True, env=env, timeout=120)
        res = json.loads(r.stdout)["plays"][0]["tasks"][0]["hosts"]["localhost"]
        return not res.get("failed", False), res.get("msg", "")

    def test_release(self):
        self.assertTrue(self.run_gate("release", ansible_facts={"distribution_version": "26.04"})[0])
        ok, msg = self.run_gate("release", ansible_facts={"distribution_version": "24.04"})
        self.assertFalse(ok)
        self.assertIn("encryption.ipsec.hybrid required needs Ubuntu 26.04", msg)
        self.assertIn("this host is Ubuntu 24.04", msg)

    def test_strongswan_version(self):
        for version, want in (("6.0.4-1ubuntu3.2", True), ("6.0.2-1", True), ("6.0.1-2", False),
                              ("5.9.13-2ubuntu4.24.04.5", False)):
            ok, msg = self.run_gate("version", _sbn_hybrid_swver={"stdout": version})
            self.assertEqual(ok, want, version)
            if not want:
                self.assertIn("needs strongSwan 6.0.2 or later", msg)

    def test_openssl_offers_the_kem(self):
        for kem in ("mlkem768", "mlkem1024"):
            self.assertTrue(self.run_gate("kem", kem=kem, _sbn_hybrid_kems={"rc": 0, "stdout": KEMS_DEFAULT})[0], kem)
        ok, msg = self.run_gate("kem", _sbn_hybrid_kems={"rc": 0, "stdout": "  { 1.3.101.110, X25519 } @ default\n"})
        self.assertFalse(ok)
        self.assertIn("encryption.ipsec.hybrid needs ML-KEM-768 from OpenSSL 3.5 or later", msg)
        # OpenSSL 3.0 (24.04) has no -kem-algorithms entry for ML-KEM and may exit non-zero
        self.assertFalse(self.run_gate("kem", _sbn_hybrid_kems={"rc": 1, "stdout": ""})[0])

    def test_under_fips_the_module_itself_provides_the_kem(self):
        self.assertTrue(self.run_gate("kem", simple_bn_fips=True, _sbn_hybrid_kems={"rc": 0, "stdout": KEMS_FIPS})[0])
        # the default provider's ML-KEM does not count under FIPS
        for out in (KEMS_DEFAULT, KEMS_CLASSICAL):
            ok, msg = self.run_gate("kem", simple_bn_fips=True, _sbn_hybrid_kems={"rc": 0, "stdout": out})
            self.assertFalse(ok)
            self.assertIn("simple_bn_fips: the FIPS provider on this host does not provide ML-KEM-768", msg)
            self.assertIn("set encryption.ipsec.hybrid: off", msg)

    def test_charon_registers_the_kem(self):
        self.assertTrue(self.run_gate("charon", _sbn_hybrid_charon={"rc": 0})[0])
        ok, msg = self.run_gate("charon", kem="mlkem1024", _sbn_hybrid_charon={"rc": 1})
        self.assertFalse(ok)
        self.assertIn("does not register ML_KEM_1024 from its openssl plugin", msg)

    def test_off_runs_no_gate(self):
        block = next(t for t in TASKS if "block" in t)
        for t in (GATES["release"], GATES["charon"], block):
            self.assertEqual(t["when"], "_sbn_ipsec.conf.hybrid != 'off'", t["name"])


class HybridTaskOrder(unittest.TestCase):
    def test_release_gate_comes_before_the_install_and_charon_check_before_the_reload(self):
        names = [t["name"] for t in TASKS]
        self.assertLess(names.index(GATES["release"]["name"]), names.index("simple-bn | ipsec - strongSwan (charon-systemd and swanctl)"))
        block = next(i for i, t in enumerate(TASKS) if "block" in t)
        self.assertLess(block, names.index("simple-bn | ipsec - the connection (mode 600)"))
        self.assertLess(names.index(GATES["charon"]["name"]),
                        names.index("simple-bn | ipsec - load the connection (an initiator dials the gateway)"))
        self.assertGreater(names.index(GATES["charon"]["name"]), names.index("simple-bn | ipsec - charon runs on the FIPS provider"))

    def test_the_kem_check_reads_the_fips_configuration_under_fips(self):
        t = task("hybrid - OpenSSL's providers offer the ML-KEM method")
        self.assertIn("simple_bn_fips_openssl_conf", t["environment"])
        self.assertEqual(t["ansible.builtin.command"], "openssl list -kem-algorithms")


if __name__ == "__main__":
    unittest.main()
