#!/usr/bin/env python3
"""ops/e2e/vm/types/small-computer.sh: gate row J12 at the VM tier.

A machine of the small-computer family is taken through the Raspberry Pi 5 builder's
own encryption, Tang and FIPS steps (ops/rpi-base-image), with its root on an NVMe
controller, and then held by doctor --target --live. The steps run unchanged except
for what a GRUB machine needs: the root partition given by name, and the kernel
command line in /etc/default/grub.d when there is no cmdline.txt."""
import re
import subprocess
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
TYPE = ROOT / "ops/e2e/vm/types/small-computer.sh"
RPI = ROOT / "ops/rpi-base-image"


class SmallComputerType(unittest.TestCase):
    def test_the_type_runs_the_builders_own_steps_on_an_nvme_root(self):
        src = TYPE.read_text()
        self.assertIn("VM_ROOT_BUS=nvme", src)
        self.assertIn("ROOT_PART=/dev/nvme0n1p1", src)
        for step in ("helper-scripts/encrypt-rootfs.sh", "04-bind-tang.sh", "05-enable-fips.sh"):
            self.assertIn('"$SC/%s"' % step, src, step)
        for case in ("encrypt-rootfs", "bind-tang", "unlocked-unattended", "enable-fips", "unlocked-unattended-fips", "doctor-live"):
            self.assertRegex(src, r"step %s " % re.escape(case))
        # The board is the one row a VM cannot pass.
        self.assertIn('step doctor-live 1 "small-computer $NODE board"', src)

    def test_the_hold_is_gone_before_tang_is_bound(self):
        src = TYPE.read_text()
        bind = src[src.index("sc_bind_tang() {"):]
        self.assertLess(bind.index("rm -f /etc/default/grub.d/91-goat-vm-hold.cfg"), bind.index("04-bind-tang.sh\" ||"))

    def test_vm_types_runs_it_with_a_tang_server_on_the_runner(self):
        wf = yaml.safe_load((ROOT / ".github/workflows/vm-types.yml").read_text())
        job = next(j for j in wf["jobs"].values() if "matrix" in j.get("strategy", {}) and "network-tap" in j["strategy"]["matrix"].get("type", []))
        self.assertIn("small-computer", job["strategy"]["matrix"]["type"])
        installs = " ".join(s.get("run", "") for s in job["steps"])
        for pkg in ("tang", "jose", "socat"):
            self.assertRegex(installs, r"openssh-client[^\n]*\b%s\b" % pkg)

    def test_vm_sh_puts_the_root_on_nvme_when_asked(self):
        src = (ROOT / "ops/e2e/vm/vm.sh").read_text()
        self.assertIn('-device "nvme,drive=root,serial=goatroot,bootindex=0"', src)
        self.assertIn('"${VM_DISK_SIZE:-20G}"', src)

    def test_run_sh_holds_a_type_as_its_target(self):
        src = (ROOT / "ops/e2e/vm/run.sh").read_text()
        self.assertIn('TARGET="${TARGET:-$TYPE}"', src)
        self.assertIn('--class "$TARGET"', src)
        self.assertIn('doctor --target "$TARGET"', src)


class PiStepsOnAGrubMachine(unittest.TestCase):
    def test_encrypt_rootfs_takes_the_root_partition_by_name(self):
        src = (RPI / "helper-scripts/encrypt-rootfs.sh").read_text()
        self.assertIn('if [ -n "${ROOT_PART:-}" ]; then', src)
        self.assertEqual(subprocess.run(["sh", "-n", str(RPI / "helper-scripts/encrypt-rootfs.sh")]).returncode, 0)

    def test_bind_tang_needs_no_cmdline_txt_when_initramfs_conf_sets_ip(self):
        src = (RPI / "04-bind-tang.sh").read_text()
        step5 = src[src.index("Step 5/5"):]
        self.assertLess(step5.index("grep -q '^IP=' /etc/initramfs-tools/initramfs.conf"), step5.index('cmdline.txt not found'))

    def test_enable_fips_sets_fips_on_the_grub_command_line(self):
        src = (RPI / "05-enable-fips.sh").read_text()
        self.assertIn('GRUB_FIPS="/etc/default/grub.d/90-goat-fips.cfg"', src)
        self.assertIn("GRUB_CMDLINE_LINUX=\"$GRUB_CMDLINE_LINUX fips=1\"", src)


if __name__ == "__main__":
    unittest.main()
