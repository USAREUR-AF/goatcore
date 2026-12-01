"""A host whose inventory line goes through a ProxyJump, and sets its own
ansible_ssh_common_args (even ones that would drop the pin), still has its host
key checked against the goatnet's known_hosts: ansible.cfg's ssh_args come first
on the ssh command line, and ssh takes an option's first value. The command
ansible builds is captured by a stand-in ssh, and read with ssh -G as ssh reads it."""
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KH = "/o/inventory/zagros/known_hosts"


@unittest.skipUnless(shutil.which("ansible") and shutil.which("ssh"), "needs ansible and an ssh client")
class ProxyJumpKeepsThePin(unittest.TestCase):
    def test_the_jump_hosts_target_is_checked_against_the_goatnet_file(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            stub = d / "ssh"
            stub.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$STUB_OUT"\nexit 255\n')
            stub.chmod(0o755)
            (d / "inv.ini").write_text('[g]\nx ansible_host=192.0.2.1 ansible_user=u ansible_ssh_common_args="-o ProxyJump=jump@192.0.2.2 '
                                       '-o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=no"\n')
            env = {**os.environ, "STUB_OUT": str(d / "argv"), "GOAT_KNOWN_HOSTS": KH, "ANSIBLE_SSH_EXECUTABLE": str(stub),
                   "HOME": str(d), "ANSIBLE_LOCAL_TEMP": str(d / "tmp")}
            subprocess.run(["ansible", "x", "-i", str(d / "inv.ini"), "-m", "raw", "-a", "true"], cwd=ROOT / "ops/ansible",
                           env=env, capture_output=True, text=True, timeout=120)
            argv = (d / "argv").read_text().split("\n")
            self.assertIn("ProxyJump=jump@192.0.2.2", argv, "the host's own options are passed")
            opts = argv[:argv.index("192.0.2.1")] if "192.0.2.1" in argv else argv
            eff = subprocess.run(["ssh", "-G", *[o for o in opts if o], "192.0.2.1"], env={**env, "HOME": str(d)},
                                 capture_output=True, text=True, timeout=30).stdout.splitlines()
            self.assertIn("stricthostkeychecking true", eff)
            self.assertIn(f"userknownhostsfile {KH}", eff)
            self.assertIn("globalknownhostsfile /dev/null", eff)


if __name__ == "__main__":
    unittest.main()
