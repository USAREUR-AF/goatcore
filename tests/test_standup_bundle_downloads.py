#!/usr/bin/env python3
"""A run with a site bundle puts the bundle's downloads where the roles look for them
(docs/design/site-bundle.md section 5, the binaries).

`goatbuilder bundle` writes each download a role declares with a digest to
`bin/<hex>` and lists it in manifest.json as an item of kind binary, with the dest
ops/scripts/bundle-binaries.py renders. ops/ansible/standup-bundle-sources.yml, which
standup and join-node run with --bundle before the first package, copies each one to
the row's `dest` on the host. Each role's get_url names the same checksum and does not
force the download, so it finds the file in place and fetches nothing.

Run: python3 -m pytest tests/test_standup_bundle_downloads.py -v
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


def declared_rows():
    out = subprocess.run(
        ["python3", str(ROOT / "ops/scripts/bundle-binaries.py"), "--arch", "amd64"],
        capture_output=True, text=True, cwd=ROOT, check=True,
    ).stdout
    return [r for r in json.loads(out) if r["check"] == "declared"]


def get_url_tasks(tree, acc):
    if isinstance(tree, list):
        for t in tree:
            get_url_tasks(t, acc)
    elif isinstance(tree, dict):
        if "get_url" in tree or "ansible.builtin.get_url" in tree:
            acc.append(tree)
        for k in ("block", "rescue", "always", "tasks", "pre_tasks", "post_tasks"):
            if k in tree:
                get_url_tasks(tree[k], acc)
    return acc


class EachRoleFetchesOnlyWhatIsNotInPlace(unittest.TestCase):
    def test_every_declared_download_names_its_checksum_and_is_not_forced(self):
        # get_url with a checksum and force off returns "file already exists" when
        # dest holds those bytes, and downloads when it does not or they differ.
        rows = declared_rows()
        self.assertGreater(len(rows), 0)
        for r in rows:
            tasks = [t for t in get_url_tasks(yaml.safe_load((ANSIBLE / r["file"]).read_text()), []) if t.get("name") == r["task"]]
            self.assertEqual(len(tasks), 1, f"{r['file']}: one get_url task named {r['task']!r}")
            g = tasks[0].get("get_url") or tasks[0]["ansible.builtin.get_url"]
            self.assertTrue(g.get("checksum"), f"{r['file']}: {r['task']} names no checksum")
            self.assertIn(g.get("force", False), (False, "false", "no"), f"{r['file']}: {r['task']} forces the download, so a file in place is fetched again")


@unittest.skipUnless(shutil.which("ansible-playbook"), "needs ansible-playbook")
class ThePlayPutsEachDownloadInPlace(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.bundle = self.tmp / "bundle"
        (self.bundle / "bin").mkdir(parents=True)
        self.root = self.tmp / "host"

    def put(self, data, dest, name="x.tar.gz"):
        sha = hashlib.sha256(data).hexdigest()
        (self.bundle / "bin" / sha).write_bytes(data)
        return {"kind": "binary", "name": name, "digest": f"sha256:{sha}", "source": f"bin/{sha}", "dest": dest,
                "url": f"https://downloads.example.org/{name}", "file": "roles/example/tasks/main.yml",
                "task": "example | download", "item": None}

    def manifest(self, items):
        image = {"kind": "image", "name": "example/a", "digest": "sha256:" + "0" * 64, "source": "example/a@sha256:" + "0" * 64}
        (self.bundle / "manifest.json").write_text(json.dumps({"arch": "amd64", "items": [image, *items], "not_in_bundle": []}))

    def play(self, *extra):
        inv = self.tmp / "inventory.ini"
        inv.write_text("[zsaas_hosts]\nlocalhost ansible_connection=local\n")
        env = dict(os.environ, ANSIBLE_LOCALHOST_WARNING="false", ANSIBLE_INVENTORY_UNPARSED_WARNING="false")
        env.pop("GOAT_DEPLOY_OFFLINE", None)
        return subprocess.run(
            ["ansible-playbook", "-i", str(inv), str(PLAY), "-e", "target=zsaas_hosts",
             "-e", f"standup_bundle={self.bundle}", "-e", "ansible_become=false",
             "-e", f"lab_root={self.root}", "-e", f"ansible_python_interpreter={shutil.which('python3')}", *extra],
            capture_output=True, text=True, cwd=ANSIBLE, env=env,
        )

    def test_each_download_is_at_its_dest_with_the_host_vars_its_dest_names(self):
        self.manifest([self.put(b"exporter\n", "{{ lab_root }}/var/cache/ntp-hygiene/exporter.tar.gz"),
                       self.put(b"backend\n", "{{ lab_root }}/opt/{{ site_id }}-zenoh/backend.zip"),
                       self.put(b"key\n", "{{ lab_root }}/etc/keys/", name="vendor.asc")])
        r = self.play("-e", "site_id=zagros")
        self.assertEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-2000:])
        self.assertEqual((self.root / "var/cache/ntp-hygiene/exporter.tar.gz").read_bytes(), b"exporter\n")
        self.assertEqual((self.root / "opt/zagros-zenoh/backend.zip").read_bytes(), b"backend\n")
        self.assertEqual((self.root / "etc/keys/vendor.asc").read_bytes(), b"key\n", "a dest ending in / is a directory")

    def test_a_dest_naming_a_value_the_host_lacks_stops_the_run(self):
        self.manifest([self.put(b"x\n", "{{ lab_root }}/opt/{{ no_such_value }}/x")])
        r = self.play()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("no_such_value", r.stdout)

    def test_a_bundle_with_no_binaries_places_nothing(self):
        self.manifest([])
        r = self.play()
        self.assertEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-2000:])
        self.assertFalse(self.root.exists())

    def test_a_bundle_with_no_manifest_stops_the_run(self):
        # Every bundle goatbuilder writes has a manifest; without it nothing could be
        # put in place, and each role would fetch its download.
        r = self.play()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("manifest.json", r.stdout)
        self.assertFalse(self.root.exists())

    def test_a_download_whose_bytes_do_not_have_its_digest_stops_the_run_and_is_not_placed(self):
        good = self.put(b"exporter\n", "{{ lab_root }}/var/cache/ntp-hygiene/exporter.tar.gz")
        bad = self.put(b"backend\n", "{{ lab_root }}/opt/zenoh/backend.zip")
        (self.bundle / bad["source"]).write_bytes(b"other bytes\n")
        self.manifest([good, bad])
        r = self.play()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("backend.zip", r.stdout)
        self.assertFalse((self.root / "opt/zenoh/backend.zip").exists())
        self.assertFalse((self.root / "var/cache/ntp-hygiene/exporter.tar.gz").exists(), "nothing is placed when one item is wrong")


if __name__ == "__main__":
    unittest.main()
