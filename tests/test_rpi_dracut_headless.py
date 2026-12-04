"""The Pi builder's Ubuntu 26.04 headless-unlock step (ops/rpi-base-image/dracut/03b-headless-unlock.sh).

26.04's raspi image builds its initramfs with dracut and opens LUKS with
systemd-cryptsetup, so the 24.04 step (../03b-headless-dropbear-unlock.sh, on
dropbear-initramfs and initramfs-tools) has a second form: a goat dracut module
(dracut/modules.d/60goat-dropbear) that runs dropbear in the initramfs, with
one operator key whose only command answers systemd-cryptsetup's passphrase
prompt. These tests run the step against a stubbed root directory
(GOAT_TEST_ROOT) with stubbed root-only commands on PATH; no key here is real
(ssh-keygen makes them). ops/ci/test-rpi-dracut-headless-linux.sh builds a
real 26.04 initramfs with the module.
"""
import os
import shutil
import stat
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DRACUT_DIR = ROOT / "ops" / "rpi-base-image" / "dracut"
STEP = DRACUT_DIR / "03b-headless-unlock.sh"
MODULE = DRACUT_DIR / "modules.d" / "60goat-dropbear"
BASH = os.environ.get("BASH_UNDER_TEST") or shutil.which("bash")

CIP, GW, MASK = "192.0.2.20", "192.0.2.1", "255.255.255.0"
IP_WORD = f"ip={CIP}::{GW}:{MASK}::eth0:none"
CMDLINE = ("console=serial0,115200 multipath=off dwc_otg.lpm_enable=0 console=tty1 "
           "root=/dev/mapper/rootfs rootfstype=ext4 rootwait fixrtc quiet "
           "rd.luks.name=0b1e5e2a-6f0c-4f7e-9a51-3c2d8f4e7a10=rootfs")
KVERS = ("6.17.0-1004-raspi", "6.17.0-1007-raspi")

# Root-only and Pi-only commands, stubbed. Each appends its argv to $STUB_LOG.
STUBS = {
    "id": """
        #!/usr/bin/env bash
        if [ "${1:-}" = -u ]; then echo "${STUB_UID:-0}"; else /usr/bin/id "$@"; fi
    """,
    "chown": """
        #!/usr/bin/env bash
        echo "chown $*" >> "$STUB_LOG"
    """,
    "apt-get": """
        #!/usr/bin/env bash
        echo "apt-get $*" >> "$STUB_LOG"
    """,
    "dpkg-query": """
        #!/usr/bin/env bash
        # dpkg-query -W -f='${Status}' <pkg>
        pkg="${*: -1}"
        case " ${STUB_INSTALLED-dropbear-bin dracut-network} " in
            *" $pkg "*) printf 'install ok installed' ;;
            *) exit 1 ;;
        esac
    """,
    "dracut": """
        #!/usr/bin/env bash
        # dracut -f <image> <kver>: the image's listing and files beside it.
        echo "dracut $*" >> "$STUB_LOG"
        [ "$1" = -f ] || exit 9
        img="$2"; r="$GOAT_TEST_ROOT"
        echo "initramfs $3" > "$img"
        {
            echo "-rwxr-xr-x 1 root root 1 Dec  4 00:00 usr/sbin/dropbear"
            echo "-rw-r--r-- 1 root root 1 Dec  4 00:00 usr/lib/systemd/system/goat-dropbear.service"
            echo "lrwxrwxrwx 1 root root 1 Dec  4 00:00 usr/lib/systemd/system/initrd.target.wants/goat-dropbear.service -> ../goat-dropbear.service"
            echo "-rwxr-xr-x 1 root root 1 Dec  4 00:00 usr/bin/goat-unlock"
            echo "-rwxr-xr-x 1 root root 1 Dec  4 00:00 usr/bin/systemd-tty-ask-password-agent"
            echo "-rw------- 1 root root 1 Dec  4 00:00 etc/dropbear/goat_ed25519_host_key"
            echo "-rw------- 1 root root 1 Dec  4 00:00 root/.ssh/authorized_keys"
            echo "-rw-r--r-- 1 root root 1 Dec  4 00:00 usr/lib/modules/$3/kernel/drivers/net/ethernet/cadence/macb.ko.zst"
        } > "$img.list"
        mkdir -p "$img.d/root/.ssh"
        cp "$r/etc/goat/initramfs-ssh/authorized_keys" "$img.d/root/.ssh/authorized_keys"
    """,
    "flash-kernel": """
        #!/usr/bin/env bash
        # Copies the newest kernel's initramfs to the firmware partition, as on a Pi.
        echo "flash-kernel $*" >> "$STUB_LOG"
        [ -z "${STUB_FLASH_NOOP:-}" ] || exit 0
        r="$GOAT_TEST_ROOT"
        newest="$(ls -d "$r"/boot/initrd.img-* | grep -vE '\\.(list|d)$' | sort -V | tail -1)"
        fw="$r/boot/firmware"
        if [ -d "$fw/current" ]; then
            # Method pi-try: the image goes to new/, with current/'s cmdline.txt,
            # and new/ is marked for the tryboot boot.
            mkdir -p "$fw/new"
            cp "$fw/current/cmdline.txt" "$fw/new/cmdline.txt"
            fw="$fw/new"
            echo unknown > "$fw/state"
        fi
        rm -rf "$fw/initrd.img" "$fw/initrd.img.list" "$fw/initrd.img.d"
        cp "$newest" "$fw/initrd.img"
        cp "$newest.list" "$fw/initrd.img.list"
        cp -R "$newest.d" "$fw/initrd.img.d"
    """,
    "lsinitrd": """
        #!/usr/bin/env bash
        echo "lsinitrd $*" >> "$STUB_LOG"
        if [ "$1" = -f ]; then cat "$3.d/${2#/}"; else cat "$1.list"; fi
    """,
    "dropbearkey": """
        #!/usr/bin/env bash
        echo "dropbearkey $*" >> "$STUB_LOG"
        case "$1" in
            -t) [ ! -e "$4" ] || { echo "file exists" >&2; exit 1; }
                printf 'FAKE-DROPBEAR-KEY %s\\n' "$RANDOM$RANDOM" > "$4" ;;
            -y) grep -q '^FAKE-DROPBEAR-KEY ' "$3" || exit 1
                echo "Public key portion is:"
                echo "$STUB_HOSTPUB"
                echo "Fingerprint: SHA256:fakefakefake" ;;
            *) exit 9 ;;
        esac
    """,
}


# Test-local stand-in for the shared helper lib/boot-files.sh
# (firmware_files <bootdir> <name>: each copy of <name> the firmware reads, one
# "<role> <path>" a line: "all" under [all]'s os_prefix, "tryboot" under
# [tryboot]'s, or "top <bootdir>/<name>" with no os_prefix; non-zero if
# config.txt cannot be read). The real helper replaces it once it is on main.
FIRMWARE_FILES_STANDIN = r"""
firmware_files() {
    local dir="$1" name="$2" sect="[all]" line all="" try=""
    [ -r "$dir/config.txt" ] || return 1
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in
            "["*"]") sect="$line" ;;
            os_prefix=*)
                case "$sect" in
                    "[all]") all="${line#os_prefix=}" ;;
                    "[tryboot]") try="${line#os_prefix=}" ;;
                esac ;;
        esac
    done < "$dir/config.txt"
    if [ -z "$all$try" ]; then echo "top $dir/$name"; return 0; fi
    echo "all $dir/$all$name"
    [ -z "$try" ] || echo "tryboot $dir/$try$name"
}
"""


def keygen(d, name, comment="operator@zagros"):
    k = Path(d) / name
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", comment, "-f", str(k)],
                   check=True, capture_output=True)
    return (Path(str(k) + ".pub")).read_text().strip()


class Pi:
    """A stubbed 26.04 Pi: a root directory and the commands the step runs."""

    def __init__(self, d):
        self.d = Path(d)
        self.root = self.d / "root"
        self.bin = self.d / "bin"
        self.log = self.d / "log"
        self.bin.mkdir()
        # The step runs from a copy of dracut/ that carries the helper stand-in,
        # unless the real helper is in the tree.
        self.step_dir = self.d / "dracut"
        shutil.copytree(DRACUT_DIR, self.step_dir)
        helper = self.step_dir / "lib" / "boot-files.sh"
        if not helper.exists():
            helper.parent.mkdir(exist_ok=True)
            helper.write_text(FIRMWARE_FILES_STANDIN)
        self.step = self.step_dir / STEP.name
        for name, body in STUBS.items():
            p = self.bin / name
            p.write_text(textwrap.dedent(body).lstrip())
            p.chmod(0o755)
        r = self.root
        for sub in ("etc/dracut.conf.d", "boot/firmware", "usr/lib/dracut/modules.d"):
            (r / sub).mkdir(parents=True)
        (r / "etc/os-release").write_text('NAME="Ubuntu"\nVERSION_ID="26.04"\n')
        (r / "boot/firmware/cmdline.txt").write_text(CMDLINE + "\n")
        (r / "boot/firmware/config.txt").write_text("[all]\nkernel=vmlinuz\ninitramfs initrd.img followkernel\n")
        for k in KVERS:
            (r / f"boot/vmlinuz-{k}").write_text("kernel\n")
            (r / f"lib/modules/{k}").mkdir(parents=True)
        self.key = keygen(self.d, "op")
        self.hostpub = keygen(self.d, "host", comment="root@test")

    def run(self, **env):
        e = {"PATH": f"{self.bin}:{os.environ['PATH']}", "GOAT_TEST_ROOT": str(self.root),
             "STUB_LOG": str(self.log), "STUB_HOSTPUB": self.hostpub, "CIP": CIP, "GW": GW, "MASK": MASK, "PUBKEY": self.key}
        e.update(env)
        e = {k: v for k, v in e.items() if v is not None}
        return subprocess.run([BASH, str(self.step)], capture_output=True, text=True, timeout=60, env=e)

    def path(self, rel):
        return self.root / rel

    def calls(self):
        return self.log.read_text().splitlines() if self.log.exists() else []


class Refusals(unittest.TestCase):
    """PUBKEY is one OpenSSH public key line, or a path to a .pub holding one; nothing else."""

    def setUp(self):
        self.t = tempfile.TemporaryDirectory()
        self.pi = Pi(self.t.name)

    def tearDown(self):
        self.t.cleanup()

    def refused(self, says, **env):
        r = self.pi.run(**env)
        self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(says, r.stderr)
        # Nothing on the Pi changed.
        self.assertEqual(self.pi.path("boot/firmware/cmdline.txt").read_text(), CMDLINE + "\n")
        self.assertFalse(self.pi.path("etc/goat").exists())
        self.assertEqual([c for c in self.pi.calls() if not c.startswith("lsinitrd")], [])
        return r

    def test_no_key_is_refused(self):
        self.refused("Required parameter PUBKEY is not set", PUBKEY=None)
        self.refused("Required parameter PUBKEY is not set", PUBKEY="")

    def test_two_keys_are_refused(self):
        second = keygen(self.t.name, "op2")
        self.refused("exactly one key", PUBKEY=self.pi.key + "\n" + second)
        pub = Path(self.t.name) / "two.pub"
        pub.write_text(self.pi.key + "\n" + second + "\n")
        self.refused("exactly one key", PUBKEY=str(pub))

    def test_options_before_the_key_are_refused(self):
        for opts in ('command="/bin/sh"', "no-pty", 'from="198.51.100.0/24",no-pty'):
            self.refused("options before the key", PUBKEY=f"{opts} {self.pi.key}")

    def test_unsafe_characters_are_refused(self):
        for tail in ('"', "$(reboot)", "`id`", ";x", "\x1b[2J", "\\", "\r"):
            self.refused("characters", PUBKEY=self.pi.key + tail)

    def test_a_line_that_is_not_a_key_is_refused(self):
        for bad in ("hello", "ssh-ed25519", "ssh-ed25519 =notbase64", "ssh-ed25519 AAAAnotakey"):
            self.refused("does not look like an SSH public key line", PUBKEY=bad)

    def test_a_refused_file_is_not_echoed(self):
        f = Path(self.t.name) / "secret"
        f.write_text("not-a-key-SECRETVALUE\n")
        r = self.refused("does not look like an SSH public key line", PUBKEY=str(f))
        self.assertNotIn("SECRETVALUE", r.stderr + r.stdout)

    def test_a_private_key_file_is_refused(self):
        self.refused("private key", PUBKEY=str(Path(self.t.name) / "op"))

    def test_bad_addresses_are_refused(self):
        self.refused("CIP", CIP="192.0.2.20 rd.break")
        self.refused("GW", GW="gw")
        self.refused("MASK", MASK="255.255.255.0:x")
        self.refused("NIC", NIC="eth0 init=/bin/sh")
        self.refused("NICDRV", NICDRV='macb"')

    def test_not_root_is_refused(self):
        self.refused("Run as root", STUB_UID="1000")

    def test_another_release_is_refused(self):
        self.pi.path("etc/os-release").write_text('NAME="Ubuntu"\nVERSION_ID="24.04"\n')
        self.refused("03b-headless-dropbear-unlock.sh")


class Run(unittest.TestCase):
    def setUp(self):
        self.t = tempfile.TemporaryDirectory()
        self.pi = Pi(self.t.name)

    def tearDown(self):
        self.t.cleanup()

    def ok(self, **env):
        r = self.pi.run(**env)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r

    def mode(self, rel):
        return stat.S_IMODE(self.pi.path(rel).stat().st_mode)

    def test_files_and_modes(self):
        r = self.ok()
        p = self.pi.path
        self.assertEqual(self.mode("etc/goat/initramfs-ssh"), 0o700)
        self.assertEqual(self.mode("etc/goat/initramfs-ssh/authorized_keys"), 0o600)
        self.assertEqual(self.mode("etc/goat/initramfs-ssh/dropbear_ed25519_host_key"), 0o600)
        ak = p("etc/goat/initramfs-ssh/authorized_keys").read_text()
        self.assertEqual(ak.count("\n"), 1, ak)
        self.assertTrue(ak.rstrip("\n").endswith(" " + self.pi.key), ak)
        for opt in ("no-port-forwarding", "no-agent-forwarding", "no-X11-forwarding", 'command="/usr/bin/goat-unlock"'):
            self.assertIn(opt, ak.split(" ")[0])
        conf = p("etc/dracut.conf.d/92-goat-ssh-unlock.conf").read_text()
        self.assertIn('add_dracutmodules+=" network goat-dropbear "', conf)
        self.assertIn('add_drivers+=" macb "', conf)
        for f in ("module-setup.sh", "goat-dropbear.service", "goat-unlock.sh"):
            installed = p(f"usr/lib/dracut/modules.d/60goat-dropbear/{f}")
            self.assertEqual(installed.read_bytes(), (MODULE / f).read_bytes(), f)
        self.assertTrue(os.access(p("usr/lib/dracut/modules.d/60goat-dropbear/goat-unlock.sh"), os.X_OK))
        words = p("boot/firmware/cmdline.txt").read_text().split()
        self.assertEqual(words.count("rd.neednet=1"), 1, words)
        self.assertEqual([w for w in words if w.startswith("ip=")], [IP_WORD])
        self.assertEqual(words[:len(CMDLINE.split())], CMDLINE.split())
        self.assertRegex(r.stdout, rf"(?m)^ +ssh -p 22 (-o \S+ )?root@{CIP}$")
        self.assertIn("Safe to reboot", r.stdout)
        self.assertNotIn("piboot-try", r.stdout)
        self.assertIn(f"{CIP}-initramfs " + " ".join(self.pi.hostpub.split()[:2]), r.stdout)
        # Packages already there: no apt-get.
        self.assertFalse([c for c in self.pi.calls() if c.startswith("apt-get")])
        # Root owns the key directory.
        self.assertIn(f"chown -R 0:0 {p('etc/goat/initramfs-ssh')}", self.pi.calls())

    def test_missing_packages_are_installed(self):
        self.ok(STUB_INSTALLED="")
        calls = [c for c in self.pi.calls() if c.startswith("apt-get install")]
        self.assertEqual(len(calls), 1, self.pi.calls())
        self.assertIn("dropbear-bin", calls[0])
        self.assertIn("dracut-network", calls[0])

    def test_a_pub_file_path_is_read(self):
        pub = Path(self.t.name) / "op.pub"
        self.ok(PUBKEY=str(pub))
        ak = self.pi.path("etc/goat/initramfs-ssh/authorized_keys").read_text()
        self.assertTrue(ak.rstrip("\n").endswith(" " + self.pi.key))

    def test_every_installed_kernel_is_rebuilt_then_flashed(self):
        self.ok()
        calls = self.pi.calls()
        built = [c for c in calls if c.startswith("dracut ")]
        self.assertEqual(len(built), len(KVERS), calls)
        for k in KVERS:
            self.assertTrue(any(c.endswith(f"/boot/initrd.img-{k} {k}") for c in built), built)
        self.assertGreater(calls.index("flash-kernel "), max(calls.index(c) for c in built))

    def test_rerun_keeps_the_host_key_and_the_command_line(self):
        self.ok()
        key = self.pi.path("etc/goat/initramfs-ssh/dropbear_ed25519_host_key").read_bytes()
        cmd = self.pi.path("boot/firmware/cmdline.txt").read_text()
        ak = self.pi.path("etc/goat/initramfs-ssh/authorized_keys").read_text()
        self.ok()
        self.assertEqual(self.pi.path("etc/goat/initramfs-ssh/dropbear_ed25519_host_key").read_bytes(), key)
        self.assertEqual(self.pi.path("boot/firmware/cmdline.txt").read_text(), cmd)
        self.assertEqual(self.pi.path("etc/goat/initramfs-ssh/authorized_keys").read_text(), ak)
        self.assertEqual(len([c for c in self.pi.calls() if c.startswith("dropbearkey -t")]), 1)

    def test_an_earlier_address_is_replaced_not_doubled(self):
        self.pi.path("boot/firmware/cmdline.txt").write_text(CMDLINE + " rd.neednet=1 ip=dhcp\n")
        self.ok()
        words = self.pi.path("boot/firmware/cmdline.txt").read_text().split()
        self.assertEqual([w for w in words if w.startswith("ip=")], [IP_WORD])
        self.assertEqual(words.count("rd.neednet=1"), 1)

    def test_cmdline_is_not_replaced_when_the_write_fails(self):
        if os.geteuid() == 0:
            self.skipTest("root writes in a read-only directory")
        fw = self.pi.path("boot/firmware")
        fw.chmod(0o555)
        try:
            r = self.pi.run()
        finally:
            fw.chmod(0o755)
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertEqual(self.pi.path("boot/firmware/cmdline.txt").read_text(), CMDLINE + "\n")
        self.assertNotIn("Safe to reboot", r.stdout)

    def test_cmdline_function_keeps_the_file_when_the_write_errors(self):
        # A write that fails part way (a full disk): the temp file is not moved in.
        c = Path(self.t.name) / "cmdline.txt"
        c.write_text(CMDLINE + "\n")
        r = subprocess.run([BASH, "-c", textwrap.dedent('''
            . "$1"
            mktemp() { t="$(dirname "$1")/full.tmp"; ln -s /dev/full "$t"; echo "$t"; }
            headless_cmdline "$2" "$3"
        '''), "_", str(STEP), str(c), IP_WORD], capture_output=True, text=True, timeout=30)
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertEqual(c.read_text(), CMDLINE + "\n")
        self.assertFalse((Path(self.t.name) / "full.tmp").exists())

    def test_a_cmdline_of_more_than_one_line_is_refused(self):
        self.pi.path("boot/firmware/cmdline.txt").write_text(CMDLINE + "\nsecond line\n")
        r = self.pi.run()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("one line", r.stderr)
        self.assertEqual(self.pi.path("boot/firmware/cmdline.txt").read_text(), CMDLINE + "\nsecond line\n")

    def test_a_stale_loaded_initramfs_fails_the_step(self):
        # The firmware's copy lacks dropbear, though /boot/initrd.img-<kver> has it.
        fw = self.pi.path("boot/firmware/initrd.img")
        fw.write_text("old\n")
        Path(str(fw) + ".list").write_text("-rwxr-xr-x 1 root root 1 Dec  4 00:00 usr/bin/systemd-cryptsetup\n")
        r = self.pi.run(STUB_FLASH_NOOP="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("DO NOT REBOOT", r.stderr)
        self.assertIn("dropbear", r.stderr)
        self.assertNotIn("Safe to reboot", r.stdout)
        self.assertTrue(self.pi.path(f"boot/initrd.img-{KVERS[-1]}").exists())
        # The command line is written only after the check passes.
        self.assertEqual(self.pi.path("boot/firmware/cmdline.txt").read_text(), CMDLINE + "\n")

    def test_a_missing_loaded_initramfs_fails_the_step(self):
        r = self.pi.run(STUB_FLASH_NOOP="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("DO NOT REBOOT", r.stderr)

    def test_a_loaded_initramfs_with_another_key_fails_the_step(self):
        self.ok()
        other = keygen(self.t.name, "other")
        akd = self.pi.path("boot/firmware/initrd.img.d/root/.ssh/authorized_keys")
        akd.write_text(other + "\n")
        # Re-check only: rebuilds would overwrite; flash-kernel does nothing this time.
        dr = self.pi.bin / "dracut"
        dr.write_text("#!/usr/bin/env bash\nexit 0\n")
        r = self.pi.run(STUB_FLASH_NOOP="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("authorized_keys", r.stderr)


class BlankFirstLine(unittest.TestCase):
    def test_a_blank_first_line_keeps_the_root(self):
        with tempfile.TemporaryDirectory() as d:
            c = Path(d) / "cmdline.txt"
            c.write_text("\n" + CMDLINE + "\n")
            r = subprocess.run([BASH, "-c", '. "$1"; headless_cmdline "$2" "$3"', "_", str(STEP), str(c), IP_WORD],
                               capture_output=True, text=True, timeout=30)
            self.assertEqual(r.returncode, 0, r.stderr)
            text = c.read_text()
            self.assertEqual(text.count("\n"), 1, text)
            self.assertEqual(text.split(), CMDLINE.split() + ["rd.neednet=1", IP_WORD])


PIBOOT_CONFIG = ("[all]\nos_prefix=current/\n\n[tryboot]\nos_prefix=new/\n\n"
                 "[all]\nkernel=vmlinuz\ninitramfs initrd.img followkernel\ndtparam=watchdog=on\n")


class PibootTry(unittest.TestCase):
    """26.04's Pi 5 boots by flash-kernel's pi-try method (piboot-try): the
    firmware reads current/ for a normal boot and new/ for the tryboot boot
    (config.txt os_prefix), and flash-kernel writes the image to new/ only.
    The step requires new/ and reports current/; it writes new/cmdline.txt only."""

    def setUp(self):
        self.t = tempfile.TemporaryDirectory()
        self.pi = Pi(self.t.name)
        fw = self.fw = self.pi.path("boot/firmware")
        (fw / "config.txt").write_text(PIBOOT_CONFIG)
        (fw / "current").mkdir()
        (fw / "current/cmdline.txt").write_text(CMDLINE + "\n")
        (fw / "current/state").write_text("good\n")
        # current/ before a validated tryboot: an image without the unlock.
        (fw / "current/initrd.img").write_text("old\n")
        Path(str(fw / "current/initrd.img") + ".list").write_text(
            "-rwxr-xr-x 1 root root 1 Dec  4 00:00 usr/bin/systemd-cryptsetup\n")
        # The top-level cmdline.txt the migration left behind: the firmware does not read it.
        (fw / "cmdline.txt").write_text("stale top-level\n")

    def tearDown(self):
        self.t.cleanup()

    def test_new_passes_and_current_is_reported(self):
        r = self.pi.run()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(f"{self.fw / 'current/initrd.img'} does NOT hold the unlock yet", r.stdout)
        self.assertRegex(r.stdout, r"(?m)^ +sudo piboot-try --reboot$")
        self.assertIn("CONSOLE", r.stdout)
        self.assertNotIn("Safe to reboot", r.stdout)

    def test_only_the_tryboot_cmdline_is_written(self):
        r = self.pi.run()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        words = (self.fw / "new/cmdline.txt").read_text().split()
        self.assertEqual([w for w in words if w.startswith("ip=")], [IP_WORD])
        self.assertEqual(words.count("rd.neednet=1"), 1)
        self.assertEqual((self.fw / "current/cmdline.txt").read_text(), CMDLINE + "\n")
        self.assertEqual((self.fw / "cmdline.txt").read_text(), "stale top-level\n")

    def test_current_holding_the_unlock_is_reported_as_such(self):
        self.pi.run()
        for ext in ("", ".list"):
            shutil.copy(str(self.fw / "new/initrd.img") + ext, str(self.fw / "current/initrd.img") + ext)
        shutil.copytree(str(self.fw / "new/initrd.img") + ".d", str(self.fw / "current/initrd.img") + ".d")
        r = self.pi.run()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(f"{self.fw / 'current/initrd.img'} holds the unlock", r.stdout)

    def test_a_stale_new_copy_fails_the_step(self):
        (self.fw / "new").mkdir()
        (self.fw / "new/cmdline.txt").write_text(CMDLINE + "\n")
        (self.fw / "new/initrd.img").write_text("old\n")
        Path(str(self.fw / "new/initrd.img") + ".list").write_text(
            "-rwxr-xr-x 1 root root 1 Dec  4 00:00 usr/bin/systemd-cryptsetup\n")
        r = self.pi.run(STUB_FLASH_NOOP="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("DO NOT REBOOT", r.stderr)
        self.assertIn(str(self.fw / "new/initrd.img"), r.stderr)
        self.assertEqual((self.fw / "new/cmdline.txt").read_text(), CMDLINE + "\n")
        self.assertEqual((self.fw / "current/cmdline.txt").read_text(), CMDLINE + "\n")

    def test_current_alone_is_required(self):
        # os_prefix under [all] only: no tryboot copy, so current/ is the next boot.
        (self.fw / "config.txt").write_text("[all]\nos_prefix=current/\ninitramfs initrd.img followkernel\n")
        (self.pi.bin / "flash-kernel").write_text("#!/usr/bin/env bash\nexit 0\n")
        r = self.pi.run()
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("DO NOT REBOOT", r.stderr)
        self.assertIn(str(self.fw / "current/initrd.img"), r.stderr)
        self.assertEqual((self.fw / "current/cmdline.txt").read_text(), CMDLINE + "\n")


class Module(unittest.TestCase):
    def test_module_files_are_shellcheck_clean(self):
        sc = shutil.which("shellcheck")
        if not sc:
            self.skipTest("shellcheck is not installed")
        for f in (MODULE / "module-setup.sh", MODULE / "goat-unlock.sh", STEP):
            r = subprocess.run([sc, str(f)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"{f}\n{r.stdout}")

    def test_the_unit_stops_before_switch_root_and_forces_the_unlock_command(self):
        unit = (MODULE / "goat-dropbear.service").read_text()
        self.assertIn("Conflicts=initrd-switch-root.target", unit)
        self.assertRegex(unit, r"(?m)^Before=.*initrd-switch-root\.target")
        self.assertRegex(unit, r"(?m)^After=.*network-online\.target")
        self.assertRegex(unit, r"(?m)^WantedBy=initrd\.target")
        execs = [l for l in unit.splitlines() if l.startswith("ExecStart=")]
        self.assertEqual(len(execs), 1)
        argv = execs[0].split()
        for flag in ("-s", "-j", "-k", "-F"):
            self.assertIn(flag, argv)
        self.assertEqual(argv[argv.index("-p") + 1], "22")
        self.assertEqual(argv[argv.index("-c") + 1], "/usr/bin/goat-unlock")

    def test_the_helper_answers_systemd_cryptsetup(self):
        helper = (MODULE / "goat-unlock.sh").read_text()
        self.assertIn("systemd-tty-ask-password-agent", helper)
        self.assertIn("/run/systemd/ask-password", helper)

    def test_module_setup_installs_and_enables(self):
        ms = (MODULE / "module-setup.sh").read_text()
        for word in ("network", "systemd", "goat-dropbear.service", "/root/.ssh/authorized_keys",
                     "enable", "/usr/bin/goat-unlock", "systemd-tty-ask-password-agent"):
            self.assertIn(word, ms)


if __name__ == "__main__":
    unittest.main()
