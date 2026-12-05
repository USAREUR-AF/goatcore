#!/usr/bin/env python3
"""ops/goatbuilder/bundle-ubuntu.yaml names a container for each Ubuntu release a site
bundle can be built for: Ubuntu 24.04 (noble) and 26.04 (resolute), the two releases a
goatnet's machines run. Each is the release's official image, pinned by the digest of
its multi-arch index, so the amd64 and arm64 bundles are resolved in the same image.
`goatbuilder bundle --ubuntu <release>` refuses a release with no entry (GB-539)."""
import json
import re
import shutil
import subprocess
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
TABLE = yaml.safe_load((ROOT / "ops/goatbuilder/bundle-ubuntu.yaml").read_text())


class BundleUbuntuReleases(unittest.TestCase):
    def test_both_releases_a_goatnet_runs_have_an_entry(self):
        releases = TABLE["releases"]
        self.assertEqual({r: releases[r]["codename"] for r in ("24.04", "26.04")}, {"24.04": "noble", "26.04": "resolute"})

    def test_each_image_is_the_releases_official_image_by_digest(self):
        for release, entry in TABLE["releases"].items():
            with self.subTest(release=release):
                self.assertRegex(entry["image"], rf"^ubuntu:{re.escape(release)}@sha256:[0-9a-f]{{64}}$")

    @unittest.skipUnless(shutil.which("docker"), "docker reads the registry")
    def test_each_digest_is_a_multi_arch_index_with_amd64_and_arm64(self):
        for release, entry in TABLE["releases"].items():
            with self.subTest(release=release):
                ref = "ubuntu@" + entry["image"].split("@", 1)[1]
                p = subprocess.run(["docker", "manifest", "inspect", ref], capture_output=True, text=True, timeout=120)
                if p.returncode != 0:
                    self.skipTest(f"the registry did not answer for {ref}: {p.stderr.strip()[:200]}")
                archs = {m["platform"]["architecture"] for m in json.loads(p.stdout).get("manifests", [])}
                self.assertLessEqual({"amd64", "arm64"}, archs)


if __name__ == "__main__":
    unittest.main()
