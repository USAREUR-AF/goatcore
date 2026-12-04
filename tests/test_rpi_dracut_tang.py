"""The Pi builder's Ubuntu 26.04 Tang step (ops/rpi-base-image/dracut/04-bind-tang.sh).

26.04's raspi image boots through dracut and systemd-cryptsetup, so its Tang
unlock is a second form of ../04-bind-tang.sh (the 24.04 step, on
initramfs-tools). The binding on the device is the same; what changes is how
the initramfs reaches the server and answers the prompt: clevis-dracut's
modules, and the network words on the kernel command line. These tests read
that without a Pi or root. ops/ci/test-rpi-tang-linux.sh binds a real LUKS2
device to a real tangd with this step; ops/ci/test-rpi-dracut-tang-linux.sh
builds a real 26.04 initramfs with its dracut configuration.
"""
import os
import re
import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
STEP = ROOT / "ops" / "rpi-base-image" / "dracut" / "04-bind-tang.sh"
BASH = os.environ.get("BASH_UNDER_TEST") or shutil.which("bash")

UUID = "0b1e5e2a-6f0c-4f7e-9a51-3c2d8f4e7a10"
# The command line the 26.04 encryption helper leaves: the LUKS root named.
CMDLINE = f"console=serial0,115200 multipath=off dwc_otg.lpm_enable=0 console=tty1 root=/dev/mapper/rootfs rootfstype=ext4 rootwait fixrtc quiet rd.luks.name={UUID}=rootfs"
THP = "a" * 43
URL = "http://192.0.2.10"


def run(script, *args, env=None):
    return subprocess.run([BASH, "-c", textwrap.dedent(script), "_", *map(str, args)],
                          capture_output=True, text=True, timeout=30, env=env)


def fns(body, *args):
    # The step's functions alone; its main runs only when it is executed.
    return run('. "$1"\nshift\n' + body, STEP, *args)


def step(*args, **env):
    e = {"PATH": os.environ["PATH"], **env}
    return subprocess.run([BASH, str(STEP), *args], capture_output=True, text=True, timeout=30, env=e)


class Cmdline(unittest.TestCase):
    def cmdline(self, text, uuid=UUID, runs=1):
        with tempfile.TemporaryDirectory() as d:
            c = Path(d) / "cmdline.txt"
            c.write_text(text + "\n")
            for _ in range(runs):
                r = fns('tang_cmdline "$1" "$2"', c, uuid)
                if r.returncode:
                    return r, None
            return r, c.read_text()

    def test_the_initramfs_brings_the_network_up_by_dhcp_and_waits_for_it(self):
        r, text = self.cmdline(CMDLINE, runs=2)  # a second run changes nothing
        self.assertEqual(r.returncode, 0, r.stderr)
        words = text.split()
        self.assertEqual(words.count("rd.neednet=1"), 1, words)
        self.assertEqual(words.count("ip=dhcp"), 1, words)
        # Every word already there stays, in its order.
        self.assertEqual([w for w in words if w not in ("rd.neednet=1", "ip=dhcp")], CMDLINE.split())
        self.assertEqual(text.count("\n"), 1)

    def test_an_address_already_on_the_command_line_is_kept(self):
        # 03b's static address for the initramfs's SSH: dracut's network uses it.
        static = CMDLINE + " ip=192.0.2.20::192.0.2.1:255.255.255.0::eth0:none"
        r, text = self.cmdline(static)
        self.assertEqual(r.returncode, 0, r.stderr)
        words = text.split()
        self.assertNotIn("ip=dhcp", words)
        self.assertEqual(len([w for w in words if w.startswith("ip=")]), 1, words)
        self.assertEqual(words.count("rd.neednet=1"), 1, words)

    def test_a_root_the_encryption_has_not_named_is_refused(self):
        r, text = self.cmdline(CMDLINE.replace(f" rd.luks.name={UUID}=rootfs", ""))
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("rd.luks.name", r.stderr)
        self.assertIn("encrypt-rootfs.sh", r.stderr)

    def test_a_command_line_that_names_another_device_is_refused(self):
        r, text = self.cmdline(CMDLINE, uuid="11111111-2222-3333-4444-555555555555")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(UUID, r.stderr)


class DracutConf(unittest.TestCase):
    def test_the_initramfs_carries_clevis_and_its_tang_pin(self):
        r = fns("tang_dracut_conf")
        self.assertEqual(r.returncode, 0, r.stderr)
        mods = re.search(r'add_dracutmodules\+="([^"]*)"', r.stdout).group(1).split()
        self.assertEqual(set(mods), {"clevis", "clevis-pin-tang"}, r.stdout)
        # Module names only: the 26.04 encryption step's configuration (03) carries the rest.
        self.assertNotRegex(r.stdout, r"(?m)^(?!#)\s*hostonly")


class Rebuild(unittest.TestCase):
    """The image checked is the one the bootloader loads (/boot/firmware/initrd.img).

    flash-kernel with no argument copies the newest installed kernel's image
    there, which is not the running kernel's after an upgrade without a reboot:
    the step rebuilds every kernel's image, and reads the loaded one back.
    """

    def rebuild(self, copied):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            (d / "bin").mkdir()
            (d / "fw").mkdir()
            log = d / "calls"
            stubs = {
                "dracut": f'echo "dracut $*" >> {log}',
                # flash-kernel copies "the newest kernel's" image: here, a listing.
                "flash-kernel": f'echo "flash-kernel $*" >> {log}; printf "%s\\n" {copied} > {d}/fw/initrd.img',
                "lsinitrd": 'cat "$1"',
            }
            for name, body in stubs.items():
                f = d / "bin" / name
                f.write_text("#!/bin/sh\n" + body + "\n")
                f.chmod(0o755)
            env = {"PATH": f"{d}/bin:{os.environ['PATH']}"}
            r = run('. "$1"\ntang_rebuild "$2"', STEP, d / "fw", env=env)
            return r, log.read_text() if log.exists() else ""

    HAS = "'-rwxr-xr-x 1 root root 1 Jan 1 00:00 usr/bin/clevis' '-rwxr-xr-x 1 root root 1 Jan 1 00:00 usr/bin/clevis-decrypt-tang' '-rwxr-xr-x 1 root root 1 Jan 1 00:00 usr/bin/curl' '-rw-r--r-- 1 root root 1 Jan 1 00:00 usr/lib/systemd/system/clevis-luks-askpass.path'"

    def test_every_kernel_is_rebuilt_and_the_loaded_image_is_read(self):
        r, calls = self.rebuild(self.HAS)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("dracut --regenerate-all -f", calls)
        self.assertLess(calls.index("dracut"), calls.index("flash-kernel"))

    def test_a_loaded_image_without_clevis_fails_the_step(self):
        r, _ = self.rebuild("'-rwxr-xr-x 1 root root 1 Jan 1 00:00 usr/bin/curl'")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("initrd.img has no", r.stderr)


class PibootLayout(unittest.TestCase):
    """26.04's flash-kernel on the Pi 5 is piboot-try's pi-try method.

    It moves the boot files under current/, points config.txt at them with
    os_prefix (current/ for [all], new/ for [tryboot]), writes the rebuilt image
    to new/initrd.img and copies current/cmdline.txt to new/cmdline.txt. The
    firmware reads the prefixed files, so the step reads the image in new/ and
    changes both prefixed command lines; the top-level copies are stale.
    """

    HAS = Rebuild.HAS
    LACKS = "'-rwxr-xr-x 1 root root 1 Jan 1 00:00 usr/bin/curl'"

    def fw(self, d, piboot):
        fw = Path(d) / "fw"
        fw.mkdir()
        (fw / "cmdline.txt").write_text(CMDLINE + "\n")
        if piboot:
            for sub in ("current", "new"):
                (fw / sub).mkdir()
                (fw / sub / "cmdline.txt").write_text(CMDLINE + "\n")
            (fw / "current" / "state").write_text("good\n")
            (fw / "config.txt").write_text("[all]\nos_prefix=current/\n[tryboot]\nos_prefix=new/\n")
        return fw

    def rebuild(self, piboot, top, new):
        with tempfile.TemporaryDirectory() as d:
            fw = self.fw(d, piboot)
            b = Path(d) / "bin"
            b.mkdir()
            copy = f'printf "%s\\n" {new} > {fw}/new/initrd.img' if piboot else f'printf "%s\\n" {top} > {fw}/initrd.img'
            stubs = {"dracut": "true", "flash-kernel": copy, "lsinitrd": 'cat "$1"'}
            for name, body in stubs.items():
                (b / name).write_text("#!/bin/sh\n" + body + "\n")
                (b / name).chmod(0o755)
            if piboot:  # a stale top-level image from before the migration
                (fw / "initrd.img").write_text(top.replace("'", "").replace(" -", "\n-") + "\n")
            env = {"PATH": f"{b}:{os.environ['PATH']}"}
            return run('. "$1"\ntang_rebuild "$2"', STEP, fw, env=env)

    def test_on_the_piboot_layout_the_image_read_is_the_one_in_new(self):
        r = self.rebuild(True, top=self.LACKS, new=self.HAS)
        self.assertEqual(r.returncode, 0, r.stderr)
        r = self.rebuild(True, top=self.HAS, new=self.LACKS)
        self.assertNotEqual(r.returncode, 0, "a stale top-level image with clevis must not pass")
        self.assertIn("new/initrd.img", r.stderr)

    def test_the_prefixes_are_read_from_config_txt(self):
        # Whatever directories config.txt's [all] and [tryboot] sections name.
        with tempfile.TemporaryDirectory() as d:
            fw = Path(d) / "fw"
            for sub in ("stable", "trial"):
                (fw / sub).mkdir(parents=True)
                (fw / sub / "cmdline.txt").write_text(CMDLINE + "\n")
            (fw / "cmdline.txt").write_text(CMDLINE + "\n")
            (fw / "config.txt").write_text("# comment os_prefix=nope/\n[pi5]\narm_64bit=1\n[all]\nos_prefix=stable/\n[tryboot]\nos_prefix=trial/\n")
            b = Path(d) / "bin"
            b.mkdir()
            stubs = {"dracut": "true", "lsinitrd": 'cat "$1"',
                     "flash-kernel": f'printf "%s\\n" {self.HAS} > {fw}/trial/initrd.img'}
            for name, body in stubs.items():
                (b / name).write_text("#!/bin/sh\n" + body + "\n")
                (b / name).chmod(0o755)
            env = {"PATH": f"{b}:{os.environ['PATH']}"}
            r = run('. "$1"\ntang_rebuild "$2" && tang_cmdlines "$2" "$3"', STEP, fw, UUID, env=env)
            self.assertEqual(r.returncode, 0, r.stderr)
            for sub in ("stable", "trial"):
                self.assertIn("rd.neednet=1", (fw / sub / "cmdline.txt").read_text().split(), sub)
            self.assertNotIn("rd.neednet=1", (fw / "cmdline.txt").read_text().split(), "the top-level copy is not read")

    def test_on_the_old_layout_the_top_level_image_is_read(self):
        r = self.rebuild(False, top=self.HAS, new=self.LACKS)
        self.assertEqual(r.returncode, 0, r.stderr)

    def cmdlines(self, piboot):
        with tempfile.TemporaryDirectory() as d:
            fw = self.fw(d, piboot)
            r = run('. "$1"\ntang_cmdlines "$2" "$3"', STEP, fw, UUID)
            files = {str(p.relative_to(fw)): p.read_text().split() for p in sorted(fw.rglob("cmdline.txt"))}
            return r, files

    def test_on_the_piboot_layout_both_prefixed_command_lines_change(self):
        r, files = self.cmdlines(True)
        self.assertEqual(r.returncode, 0, r.stderr)
        for f in ("current/cmdline.txt", "new/cmdline.txt"):
            self.assertIn("rd.neednet=1", files[f], f)
            self.assertIn("ip=dhcp", files[f], f)

    def test_on_the_old_layout_the_top_level_command_line_changes(self):
        r, files = self.cmdlines(False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("rd.neednet=1", files["cmdline.txt"])


class Refusals(unittest.TestCase):
    """The values are checked before anything else, root included."""

    def refused(self, says, *args, **env):
        r = step(*args, **env)
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn(says, r.stderr)

    def test_a_url_that_is_not_plain_http_to_a_host_is_refused(self):
        for url in ("ftp://192.0.2.10", "https://192.0.2.10", URL + "/adv", "", URL + "\nx"):
            self.refused("TANG_URL is the Tang server's URL", TANG_URL=url, TANG_THP=THP)

    def test_a_thumbprint_that_is_not_one_is_refused(self):
        for thp in ("short", "a" * 44, "a" * 42 + "!", "a" * 27 + "\n" + "a" * 43):
            self.refused("never trusts a key on first sight", TANG_URL=URL, TANG_THP=thp)

    def test_an_unknown_argument_is_refused(self):
        self.refused("--device-only", "--bogus", TANG_URL=URL, TANG_THP=THP)

    def test_good_values_reach_the_root_check(self):
        if os.geteuid() == 0:
            self.skipTest("runs as root")
        self.refused("Run as root", TANG_URL=URL, TANG_THP=THP)


if __name__ == "__main__":
    unittest.main()
