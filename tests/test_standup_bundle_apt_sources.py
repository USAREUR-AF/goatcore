#!/usr/bin/env python3
"""A run with a site bundle lists each other apt source the bundle mirrors only with the
key the checkout pins for it (docs/design/site-bundle.md section 5, the packages).

`goatbuilder bundle --ubuntu` mirrors each apt source other than the archive that the
site's packages come from (Docker's) under apt/sources/<name>/, with its signing key at
apt/sources/<name>/key.asc or key.gpg (ops/scripts/bundle-apt.sh). apt checks the
source's packages against that key, so the key decides what the host installs as root.
ops/ansible/standup-bundle-sources.yml therefore lists a source only when this
checkout's ops/scripts/bundle-packages.py --sources declares it for the target group and
the bundle's key has the sha256 the role pins. Any other source stops the run before the
host is changed (GB-582).

The checkout's declared sources here come from a stand-in that prints sources.json and
records how the play ran it. tests/test_standup_bundle_sources.py installs from a real
mirror of Docker's source on a host with no network.

Run: python3 -m pytest tests/test_standup_bundle_apt_sources.py -v
"""
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
ANSIBLE = ROOT / "ops/ansible"
PLAY = ANSIBLE / "standup-bundle-sources.yml"
KEY = b"-----BEGIN PGP PUBLIC KEY BLOCK-----\nexample\n"


@unittest.skipUnless(shutil.which("ansible-playbook"), "needs ansible-playbook")
class OtherAptSources(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.bundle = self.tmp / "bundle"
        self.root = self.tmp / "host"
        apt = self.bundle / "apt"
        (apt / "dists/noble/main/binary-amd64").mkdir(parents=True)
        (apt / "dists/noble/main/binary-amd64/Packages.xz").write_bytes(b"")
        (self.bundle / "manifest.json").write_text('{"arch": "amd64", "items": [], "not_in_bundle": []}\n')
        self.lister = self.tmp / "lister.py"
        self.lister.write_text(
            "import sys, pathlib\n"
            "here = pathlib.Path(__file__).parent\n"
            "with open(here / 'argv.txt', 'a') as f: f.write(' '.join(sys.argv[1:]) + '\\n')\n"
            "print((here / 'sources.json').read_text())\n")
        self.declare({})

    def declare(self, pins):
        rows = [{"name": n, "uri": f"https://{n}.example.org/ubuntu", "suite": "{codename}", "components": ["stable"],
                 "key_url": f"https://{n}.example.org/gpg", "key_sha256": sha, "packages": [f"{n}-ce"]} for n, sha in pins.items()]
        (self.tmp / "sources.json").write_text(json.dumps(rows))

    def source(self, name, key=KEY, ext="asc"):
        d = self.bundle / "apt/sources" / name
        (d / "dists/noble/stable/binary-amd64").mkdir(parents=True)
        (d / "dists/noble/stable/binary-amd64/Packages.gz").write_bytes(b"")
        if key is not None:
            (d / f"key.{ext}").write_bytes(key)
        return hashlib.sha256(KEY).hexdigest()

    def play(self, *extra):
        inv = self.tmp / "inventory.ini"
        inv.write_text("[zsaas_hosts]\nlocalhost ansible_connection=local\n")
        env = dict(os.environ, ANSIBLE_LOCALHOST_WARNING="false", ANSIBLE_INVENTORY_UNPARSED_WARNING="false")
        env.pop("GOAT_DEPLOY_OFFLINE", None)
        return subprocess.run(
            ["ansible-playbook", "-i", str(inv), str(PLAY), "-e", "target=zsaas_hosts",
             "-e", f"standup_bundle={self.bundle}", "-e", "ansible_become=false",
             "-e", f"standup_bundle_sources_lister={self.lister}",
             "-e", f"standup_bundle_apt_dir={self.root}/apt",
             "-e", f"standup_bundle_apt_source={self.root}/00-goat-site-bundle.sources",
             "-e", f"ansible_python_interpreter={shutil.which('python3')}", *extra],
            capture_output=True, text=True, cwd=ANSIBLE, env=env,
        )

    def test_a_source_the_checkout_does_not_declare_stops_the_run_before_the_host_changes(self):
        self.source("docker")
        r = self.play()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("GB-582", r.stdout)
        self.assertIn("docker", r.stdout)
        self.assertFalse(self.root.exists(), "nothing is written on the host")

    def test_a_source_key_with_other_bytes_stops_the_run_before_the_host_changes(self):
        sha = self.source("docker", key=b"another key\n")
        self.declare({"docker": sha})
        r = self.play()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("GB-582", r.stdout)
        self.assertIn(sha, r.stdout, "the refusal names the pinned sha256")
        self.assertFalse(self.root.exists())

    def test_a_source_with_no_key_stops_the_run_before_the_host_changes(self):
        sha = self.source("docker", key=None)
        self.declare({"docker": sha})
        r = self.play()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("GB-582", r.stdout)
        self.assertFalse(self.root.exists())

    def test_a_declared_source_with_its_pinned_key_is_listed_with_that_key(self):
        self.declare({"docker": self.source("docker")})
        r = self.play()
        # The play goes on to apt-get update, which needs root here: what it listed
        # is written by then.
        self.assertIn("TASK [apt reads the bundle's indexes", r.stdout, r.stdout[-3000:])
        self.assertNotIn("GB-582", r.stdout)
        listed = (self.root / "00-goat-site-bundle.sources").read_text()
        self.assertIn(f"URIs: file:{self.root}/apt/sources/docker\nSuites: noble\nComponents: stable\nSigned-By: {self.root}/apt/sources/docker/key.asc\n", listed)
        self.assertIn(f"URIs: file:{self.root}/apt\nSuites: noble\nComponents: main\n", listed)
        self.assertIn("--group zsaas_hosts --sources", (self.tmp / "argv.txt").read_text())

    def test_with_no_other_source_the_checkout_s_list_is_not_read(self):
        r = self.play()
        self.assertNotIn("GB-582", r.stdout)
        self.assertFalse((self.tmp / "argv.txt").exists())
        self.assertNotIn("sources/", (self.root / "00-goat-site-bundle.sources").read_text())

    def test_the_play_reads_the_checkout_s_own_sources_by_default(self):
        play = yaml.safe_load(PLAY.read_text())[0]
        self.assertEqual(play["vars"]["standup_bundle_sources_lister"], "{{ playbook_dir }}/../scripts/bundle-packages.py")


class DockerEngineOfflineReadsTheBundle(unittest.TestCase):
    """Offline (GOAT_DEPLOY_OFFLINE=1, as goatbuilder --offline sets it) the bundle's
    mirror of Docker's source, listed by the play, is where Docker's packages come
    from. docker-engine does not list Docker's internet source or refresh against
    it: with no route out that refresh fails, and the install would stop there."""

    def tasks(self):
        return {t["name"]: t for t in yaml.safe_load((ANSIBLE / "roles/docker-engine/tasks/main.yml").read_text())}

    def test_offline_the_role_lists_no_internet_source_and_refreshes_nothing(self):
        t = self.tasks()
        for name in ("Add Docker apt source list", "Refresh apt cache after adding Docker source"):
            when = t[name]["when"]
            when = when if isinstance(when, list) else [when]
            self.assertIn("lookup('env', 'GOAT_DEPLOY_OFFLINE') != '1'", when, name)

    def test_the_install_reads_the_indexes_apt_already_has(self):
        apt = self.tasks()["Install Docker CE + Compose plugin"]["ansible.builtin.apt"]
        self.assertFalse(apt.get("update_cache", False), "an offline install would refresh against the internet")


if __name__ == "__main__":
    unittest.main()
