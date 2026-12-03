"""luks-unlock's LV carve refuses to mount an encrypted LV over a directory that
holds files and is not a mount: a node whose baseline ran before its encryption
has Docker's state there, and a mount would hide it.

The test takes the carve's mount-point probe and its refusal from
tasks/encrypted-lv-carve.yml and runs them on localhost only (connection local, no
privilege, no LVM), against temporary directories as mount points. A directory that
holds files is refused, naming it; an empty or absent one, and a mount, pass.

Skipped, and saying so, when ansible-playbook is not on PATH.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

import yaml

HERE = Path(__file__).resolve().parent
CARVE = HERE.parent / "tasks" / "encrypted-lv-carve.yml"
PROBE = "lv-carve | probe each mount point"
REFUSE = "lv-carve | REFUSE to mount an encrypted LV over a directory that holds files"


def tasks():
    """The probe and the refusal, as they are in the carve."""
    return [t for t in yaml.safe_load(CARVE.read_text()) if t.get("name", "").startswith((PROBE, REFUSE))]


def run(mount_points):
    """mount_points: {LV name: path}. Returns (returncode, output)."""
    lvs = [{"name": n, "vg": "ubuntu-vg", "mount_point": mp} for n, mp in mount_points.items()]
    play = [{"hosts": "localhost", "gather_facts": False, "vars": {"luks_encrypted_lvs": lvs}, "tasks": tasks()}]
    with tempfile.TemporaryDirectory() as tmp:
        (Path(tmp) / "play.yml").write_text(yaml.safe_dump(play, sort_keys=False))
        env = dict(os.environ, ANSIBLE_NOCOLOR="1", ANSIBLE_RETRY_FILES_ENABLED="0",
                   ANSIBLE_LOCALHOST_WARNING="False")
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-c", "local",
                            "-e", json.dumps({"ansible_python_interpreter": sys.executable}),
                            f"{tmp}/play.yml"], env=env, capture_output=True, text=True)
        return r.returncode, r.stdout + r.stderr


@unittest.skipUnless(shutil.which("ansible-playbook"), "ansible-playbook is not on PATH")
class CarveRefusesNonEmptyMountPoint(unittest.TestCase):
    def test_the_carve_has_the_probe_and_the_refusal(self):
        names = [t["name"] for t in tasks()]
        self.assertTrue(any(n.startswith(PROBE) for n in names), names)
        self.assertTrue(any(n.startswith(REFUSE) for n in names), names)

    def test_a_directory_holding_files_is_refused_naming_it(self):
        with tempfile.TemporaryDirectory() as d:
            held = Path(d) / "docker-data"
            (held / "docker").mkdir(parents=True)
            (held / "docker" / "state").write_text("x")
            empty = Path(d) / "empty"
            empty.mkdir()
            rc, out = run({"docker-data": str(held), "logs": str(empty)})
            self.assertNotEqual(rc, 0, out)
            self.assertIn(str(held), out)
            self.assertNotIn(f"{empty} holds files", out)

    def test_empty_absent_and_mounted_pass(self):
        with tempfile.TemporaryDirectory() as d:
            empty = Path(d) / "empty"
            empty.mkdir()
            rc, out = run({"a": str(empty), "b": str(Path(d) / "absent"), "c": "/"})
            self.assertEqual(rc, 0, out)


if __name__ == "__main__":
    unittest.main(verbosity=2)
