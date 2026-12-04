"""The Pi builder's Ubuntu 26.04 step set (ops/rpi-base-image/dracut/).

26.04's raspi image boots through dracut and systemd-cryptsetup, not
initramfs-tools, so its encryption steps are a second set. These tests read
what the set writes without a Pi: the next boot's command line and fstab, the
dracut configuration, and the command line the encryption helper leaves
behind. ops/ci/test-rpi-dracut-linux.sh builds a real initramfs with it.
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
SET = ROOT / "ops" / "rpi-base-image" / "dracut"
PREPARE = SET / "03-prepare-encryption.sh"
HELPER = SET / "helper-scripts" / "encrypt-rootfs.sh"
BASH = os.environ.get("BASH_UNDER_TEST") or shutil.which("bash")

# The command line 26.04's raspi server image ships, and its fstab's root line.
CMDLINE = "console=serial0,115200 multipath=off dwc_otg.lpm_enable=0 console=tty1 root=LABEL=writable rootfstype=ext4 rootwait fixrtc quiet splash"
FSTAB = "LABEL=writable\t/\text4\tdiscard,errors=remount-ro\t0\t1\nLABEL=system-boot\t/boot/firmware\tvfat\tdefaults\t0\t1\n"
UUID = "0b1e5e2a-6f0c-4f7e-9a51-3c2d8f4e7a10"


def run(script, *args):
    r = subprocess.run([BASH, "-c", textwrap.dedent(script), "_", *map(str, args)], capture_output=True, text=True, timeout=30)
    return r


class PrepareEncryption(unittest.TestCase):
    def fns(self, body, *args):
        return run('eval "$(sed -n \'/^prepare_cmdline()/,/^}/p;/^prepare_fstab()/,/^}/p;/^dracut_conf()/,/^}/p\' "$1")"\nshift\n' + body, PREPARE, *args)

    def test_the_next_boot_stops_in_the_initramfs_with_a_shell_and_root_from_the_mapping(self):
        with tempfile.TemporaryDirectory() as d:
            c = Path(d) / "cmdline.txt"
            c.write_text(CMDLINE + "\n")
            for _ in range(2):  # a second run changes nothing
                r = self.fns('prepare_cmdline "$1"', c)
                self.assertEqual(r.returncode, 0, r.stderr)
            words = c.read_text().split()
        self.assertIn("root=/dev/mapper/rootfs", words)
        self.assertNotIn("root=LABEL=writable", words)
        self.assertNotIn("splash", words)
        # dracut's shell before it waits for the root, without a root password:
        # Ubuntu's root account is locked, and dracut's emergency shell runs
        # sulogin, which opens a locked account only with SYSTEMD_SULOGIN_FORCE.
        for w in ("rd.break=initqueue", "rd.shell", "SYSTEMD_SULOGIN_FORCE=1"):
            self.assertEqual(words.count(w), 1, words)

    def test_fstab_mounts_the_root_from_the_mapping_once(self):
        with tempfile.TemporaryDirectory() as d:
            f = Path(d) / "fstab"
            f.write_text(FSTAB)
            for _ in range(2):
                r = self.fns('prepare_fstab "$1"', f)
                self.assertEqual(r.returncode, 0, r.stderr)
            lines = f.read_text().splitlines()
        roots = [l for l in lines if re.split(r"\s+", l)[1:2] == ["/"]]
        self.assertEqual(len(roots), 1, lines)
        self.assertTrue(roots[0].startswith("/dev/mapper/rootfs"), roots)
        self.assertIn("LABEL=system-boot", f"{lines}")

    def test_the_initramfs_carries_the_crypt_modules_and_the_encryption_tools(self):
        r = self.fns("dracut_conf")
        self.assertEqual(r.returncode, 0, r.stderr)
        conf = r.stdout
        mods = re.search(r'add_dracutmodules\+="([^"]*)"', conf).group(1).split()
        self.assertTrue({"crypt", "systemd-cryptsetup", "dm", "rootfs-block"} <= set(mods), conf)
        items = re.search(r'install_items\+="([^"]*)"', conf).group(1).split()
        for tool in ("cryptsetup", "e2fsck", "resize2fs", "blkid", "mount", "sync"):
            self.assertTrue(any(i.endswith("/" + tool) for i in items), (tool, items))
        drivers = re.search(r'add_drivers\+="([^"]*)"', conf).group(1).split()
        self.assertIn("dm-crypt", drivers)
        # The kernel FIPS module would refuse the raspi kernel at boot (no
        # CONFIG_CRYPTO_FIPS): it is never added.
        self.assertNotIn("fips", mods)


class ReadBack(unittest.TestCase):
    """Step 03 reads its initramfs back under pipefail, from a lister that keeps writing."""

    def test_a_long_listing_that_holds_every_tool_passes_under_pipefail(self):
        with tempfile.TemporaryDirectory() as d:
            stub = Path(d) / "lsinitrd"
            # Many lines after the tools, so a reader that stops early breaks the pipe.
            stub.write_text("#!/usr/bin/env bash\nfor t in cryptsetup e2fsck resize2fs; do echo \"-rwxr-xr-x 1 root root 1 Jan 1 00:00 usr/sbin/$t\"; done\n"
                            "echo \"-rwxr-xr-x 1 root root 1 Jan 1 00:00 usr/bin/bash\"\nyes '-rw-r--r-- 1 root root 1 Jan 1 00:00 usr/lib/filler' | head -200000\n")
            stub.chmod(0o755)
            r = run('set -euo pipefail\neval "$(sed -n \'/^initrd_carries()/,/^}/p\' "$1")"\nPATH="$2:$PATH" initrd_carries /nonexistent.img && echo CARRIES', PREPARE, d)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("CARRIES", r.stdout)
            stub.write_text("#!/usr/bin/env bash\necho \"-rwxr-xr-x 1 root root 1 Jan 1 00:00 usr/sbin/cryptsetup\"\n")
            r = run('set -euo pipefail\neval "$(sed -n \'/^initrd_carries()/,/^}/p\' "$1")"\nPATH="$2:$PATH" initrd_carries /nonexistent.img && echo CARRIES', PREPARE, d)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("usr/sbin/e2fsck is not in /nonexistent.img", r.stderr)

    def test_the_initramfs_shell_is_bash_which_the_helper_needs(self):
        # The helper is bash, and the directions run it with bash: dracut's
        # shell has only dash unless bash is put in.
        conf = subprocess.run([BASH, "-c", 'eval "$(sed -n \'/^dracut_conf()/,/^}/p\' "$1")"; dracut_conf', "_", str(PREPARE)], capture_output=True, text=True).stdout
        mods = re.search(r'add_dracutmodules\+="([^"]*)"', conf).group(1).split()
        self.assertIn("bash", mods)
        self.assertTrue(HELPER.read_text().startswith("#!/bin/bash\n"))


class EncryptHelper(unittest.TestCase):
    def finish(self, path, uuid=UUID):
        return run('eval "$(sed -n \'/^finish_cmdline()/,/^}/p\' "$1")"\nfinish_cmdline "$2" "$3"', HELPER, path, uuid)

    def test_after_encryption_the_boot_asks_for_the_passphrase_and_the_shell_is_gone(self):
        with tempfile.TemporaryDirectory() as d:
            c = Path(d) / "cmdline.txt"
            c.write_text(CMDLINE.replace("root=LABEL=writable", "root=/dev/mapper/rootfs").replace(" splash", "") + " rd.break=initqueue rd.shell SYSTEMD_SULOGIN_FORCE=1\n")
            for _ in range(2):
                r = self.finish(c)
                self.assertEqual(r.returncode, 0, r.stderr)
            words = c.read_text().split()
        self.assertEqual(words.count(f"rd.luks.name={UUID}=rootfs"), 1, words)
        self.assertIn("root=/dev/mapper/rootfs", words)
        for w in words:
            self.assertFalse(w.startswith(("rd.break", "rd.shell", "SYSTEMD_SULOGIN_FORCE")), words)

    def test_a_uuid_that_is_not_one_changes_nothing(self):
        with tempfile.TemporaryDirectory() as d:
            c = Path(d) / "cmdline.txt"
            c.write_text(CMDLINE + "\n")
            r = self.finish(c, "x; rm -rf /")
            self.assertEqual(r.returncode, 1, r.stderr)
            self.assertIn("not a LUKS UUID", r.stderr)
            self.assertEqual(c.read_text(), CMDLINE + "\n")


# A Pi 5 card on 26.04 after flash-kernel's pi-try method: the boot files under
# current/ (what the firmware boots) and new/ (what a tryboot boots), and the
# top-level copies the move left behind, which the firmware never reads.
PITRY_CONFIG = "# comment os_prefix=wrong/\n[pi5]\ndtoverlay=x\n[all]\nos_prefix=current/\n[tryboot]\nos_prefix=new/\n"
READY = CMDLINE.replace("root=LABEL=writable", "root=/dev/mapper/rootfs").replace(" splash", "") + " rd.break=initqueue rd.shell SYSTEMD_SULOGIN_FORCE=1\n"
LISTING = "".join(f"-rwxr-xr-x 1 root root 1 Jan 1 00:00 {t}\n" for t in ("usr/sbin/cryptsetup", "usr/sbin/e2fsck", "usr/sbin/resize2fs", "usr/bin/bash"))


def card(d, pitry=True, new_cmdline=READY, everywhere_else=READY):
    fw = Path(d) / "fw"
    fw.mkdir()
    (fw / "cmdline.txt").write_text(everywhere_else)
    (fw / "initrd.img").write_text("stale")
    if pitry:
        (fw / "config.txt").write_text(PITRY_CONFIG)
        for sub, text in (("current", everywhere_else), ("new", new_cmdline)):
            (fw / sub).mkdir()
            (fw / sub / "cmdline.txt").write_text(text)
            (fw / sub / "initrd.img").write_text(sub)
    else:
        (fw / "config.txt").write_text("[all]\narm_64bit=1\n")
    # lsinitrd lists the tools for new/'s image only on a pi-try card, the top-level one otherwise.
    stub = Path(d) / "bin"
    stub.mkdir()
    want = str(fw / "new" / "initrd.img") if pitry else str(fw / "initrd.img")
    (stub / "lsinitrd").write_text(f"#!/usr/bin/env bash\nif [ \"$1\" = \"{want}\" ]; then printf '%s' '{LISTING}'; else echo '-rw-r--r-- 1 root root 1 Jan 1 00:00 usr/lib/x'; fi\n")
    (stub / "lsinitrd").chmod(0o755)
    return fw, stub


class PiTry(unittest.TestCase):
    """On 26.04 a Pi 5 boots its files under config.txt's os_prefix (piboot-try's pi-try
    method): the next boot is a tryboot of new/, and current/ is the fallback."""

    def prepare(self, body, fw, stub):
        return run('set -euo pipefail\nsource "$1"\nPATH="$3:$PATH"\n' + body, PREPARE, fw, stub)

    def test_the_next_boot_is_tryboots_new_and_a_stale_top_level_copy_does_not_count(self):
        with tempfile.TemporaryDirectory() as d:
            fw, stub = card(d)
            r = self.prepare('boot_next_cmdline "$2"', fw, stub)
            self.assertEqual(r.stdout.strip(), f"{fw}/new/cmdline.txt", r.stderr)
            r = self.prepare('next_boot_ready "$2"', fw, stub)
            self.assertEqual(r.returncode, 0, r.stderr + r.stdout)
            # current/ is reported on its own, as the fallback that is not yet changed.
            self.assertIn("current/", r.stdout)
            self.assertIn("not yet", r.stdout)

    def test_new_without_the_change_is_refused_even_when_current_and_the_top_level_have_it(self):
        with tempfile.TemporaryDirectory() as d:
            fw, stub = card(d, new_cmdline=CMDLINE + "\n")
            r = self.prepare('next_boot_ready "$2"', fw, stub)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn(f"{fw}/new/cmdline.txt", r.stderr)

    def test_without_os_prefix_the_top_level_files_are_the_next_boot(self):
        with tempfile.TemporaryDirectory() as d:
            fw, stub = card(d, pitry=False)
            r = self.prepare('boot_next_cmdline "$2"; next_boot_ready "$2"', fw, stub)
            self.assertEqual(r.returncode, 0, r.stderr + r.stdout)
            self.assertEqual(r.stdout.splitlines()[0], f"{fw}/cmdline.txt")
            self.assertNotIn("not yet", r.stdout)

    def test_the_directions_name_the_tryboot_and_the_console_fallback(self):
        with tempfile.TemporaryDirectory() as d:
            fw, stub = card(d)
            r = self.prepare('next_steps "$2" /dev/nvme0n1p1', fw, stub)
            self.assertIn("piboot-try --reboot", r.stdout)
            self.assertIn("current/", r.stdout)
            self.assertIn("console", r.stdout)

    def test_the_helper_reboots_into_the_tryboot_partition_when_the_card_has_one(self):
        with tempfile.TemporaryDirectory() as d:
            fw, _ = card(d)
            dt = Path(d) / "dt"
            dt.mkdir()
            (dt / "partition").write_bytes((1).to_bytes(4, "big"))
            r = run('source "$1"\ntryboot_arg "$2" "$3"', HELPER, fw, dt)
            self.assertEqual(r.stdout.strip(), "1 tryboot", r.stderr)
            r = run('source "$1"\nboot_next_cmdline "$2"', HELPER, fw)
            self.assertEqual(r.stdout.strip(), f"{fw}/new/cmdline.txt", r.stderr)
        with tempfile.TemporaryDirectory() as d:
            fw, _ = card(d, pitry=False)
            r = run('source "$1"\ntryboot_arg "$2" "$3"', HELPER, fw, Path(d) / "none")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.strip(), "")

    def test_the_initramfs_can_read_the_boot_partition_number(self):
        conf = run('eval "$(sed -n \'/^dracut_conf()/,/^}/p\' "$1")"; dracut_conf', PREPARE).stdout
        self.assertIn("/usr/bin/od", re.search(r'install_items\+="([^"]*)"', conf).group(1).split())


class TheSetIsDracuts(unittest.TestCase):
    def test_no_initramfs_tools_mechanism_is_in_the_26_04_set(self):
        scripts = sorted(SET.rglob("*.sh"))
        self.assertTrue(scripts)
        for s in scripts:
            t = s.read_text()
            for gone in ("update-initramfs", "/etc/initramfs-tools", "keyscript=", "dropbear-initramfs", "cryptdevice=", "lsinitramfs"):
                self.assertNotIn(gone, t, f"{s.relative_to(ROOT)}: {gone}")

    def test_every_script_parses(self):
        self.assertTrue(PREPARE.is_file() and HELPER.is_file())
        for s in sorted(SET.rglob("*.sh")):
            r = subprocess.run([BASH, "-n", str(s)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"{s}: {r.stderr}")


if __name__ == "__main__":
    unittest.main()
