"""flash-spare.sh checks its inputs before it touches a disk, takes the login user as an
input, and puts the Ethernet driver and dm-crypt in the initramfs before it rebuilds it
(dropbear listens before the root is open). The input checks run here with no disk:
every refusal comes before a build or a prompt."""
import re
import subprocess
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parent.parent
SCRIPT = REPO / "ops/rpi-base-image/spare/flash-spare.sh"
KEY = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC2bQ5pm5mWg7b0YcmJ4Q3q5bJ0m6cJm7b2n4n1x2y3z test\n"  # opsec-allow: synthetic key text, never a real key


def run(tmp_path, *args):
    keys = tmp_path / "keys"
    keys.write_text(KEY)
    argv = [a.replace("KEYS", str(keys)) for a in args]
    return subprocess.run(["bash", str(SCRIPT), *argv], capture_output=True, text=True, timeout=30,
                          cwd=tmp_path, stdin=subprocess.DEVNULL)


BASE = ["--keys", "KEYS", "--netbird-version", "0.85.0", "--mac", "02:00:00:aa:bb:cc"]  # opsec-allow: synthetic locally administered MAC


def test_the_login_user_is_required(tmp_path):
    r = run(tmp_path, *BASE, "/dev/loop-none")
    assert r.returncode != 0
    assert "--user NAME is required" in r.stderr


@pytest.mark.parametrize("name", ["Root", "1abc", "a b", "x" * 33, "a;b"])
def test_a_name_that_is_not_a_login_name_is_refused(tmp_path, name):
    r = run(tmp_path, "--user", name, *BASE, "/dev/loop-none")
    assert r.returncode != 0
    assert "is not a login name" in r.stderr


def test_a_good_name_passes_the_input_checks(tmp_path):
    # Without --yes the run asks before it erases; stdin is empty, so it stops at the question.
    r = run(tmp_path, "--user", "spare_admin", *BASE, "/dev/loop-none")
    assert r.returncode != 0
    assert "Type yes" in r.stderr
    assert "error:" not in r.stderr


def test_the_ssh_target_run_gets_the_user():
    src = SCRIPT.read_text()
    m = re.search(r'^\s*args=\((.*)\)$', src, re.M)
    assert m and '--user "$LOGIN_USER"' in m.group(1)


def test_the_build_names_no_login_user_of_its_own():
    src = SCRIPT.read_text()
    assert re.search(r'useradd [^\n]*"\$u"', src)
    for line in src.splitlines():
        if "useradd" in line or "sudoers.d" in line or "/home/" in line:
            assert "$u" in line or "$LOGIN_USER" in line, line


def test_macb_and_dm_crypt_go_in_the_initramfs_modules_before_the_rebuild():
    src = SCRIPT.read_text()
    modules = src.index("/etc/initramfs-tools/modules")
    assert re.search(r"for mod in macb dm-crypt;", src)
    assert modules < src.index("update-initramfs -u")


def test_the_initrd_is_unpacked_in_the_target_not_on_the_build_machine():
    src = SCRIPT.read_text()
    assert re.search(r"^\s*ch unmkinitramfs /boot/firmware/initrd\.img ", src, re.M)
    assert not re.search(r"^\s*unmkinitramfs ", src, re.M)


# set_boot_order_nvme_first runs on the Pi after the disk is written. It is cut out of the
# script and run with a stub rpi-eeprom-config, so the record lines can be read here.
STUB = """#!/bin/sh
if [ "$1" = "--apply" ]; then
    [ -n "$APPLY_FAILS" ] && { echo "apply refused" >&2; exit 1; }
    cp "$2" "$LOG/applied.conf"
    [ -n "$STAGES" ] && touch "$BOOTFS/pieeprom.upd"
    exit 0
fi
[ -n "$READ_FAILS" ] && exit 1
printf '[all]\\nBOOT_UART=1\\n%bPOWER_OFF_ON_HALT=0\\n' "$ORDER_LINE"
"""


def boot_order(tmp_path, order_line, **env):
    src = SCRIPT.read_text()
    m = re.search(r"^set_boot_order_nvme_first\(\) \{\n.*?^\}\n", src, re.M | re.S)
    assert m, "set_boot_order_nvme_first not found"
    bootfs = tmp_path / "firmware"
    bootfs.mkdir()
    fn = m.group(0).replace("/boot/firmware/", str(bootfs) + "/")
    bindir = tmp_path / "bin"
    bindir.mkdir()
    stub = bindir / "rpi-eeprom-config"
    stub.write_text(STUB)
    stub.chmod(0o755)
    prog = "set -euo pipefail\nsay() { echo \"$*\" >&2; }\n" + fn + "set_boot_order_nvme_first\n"
    e = {"PATH": f"{bindir}:/usr/bin:/bin", "LOG": str(tmp_path), "BOOTFS": str(bootfs),
         "ORDER_LINE": order_line, **env}
    r = subprocess.run(["bash", "-c", prog], capture_output=True, text=True, timeout=30, env=e)
    rec = dict(line.split()[1:3] for line in r.stdout.splitlines() if line.startswith("RECORD "))
    applied = tmp_path / "applied.conf"
    return r, rec, (applied.read_text() if applied.exists() else None)


def test_an_sd_first_board_gets_nvme_first_and_keeps_its_other_settings(tmp_path):
    r, rec, applied = boot_order(tmp_path, "BOOT_ORDER=0xf461\\n", STAGES="1")
    assert r.returncode == 0, r.stderr
    assert rec == {"boot_order_before": "0xf461", "boot_order_set": "at-next-boot-from-sd"}
    assert "BOOT_ORDER=0xf416" in applied and "0xf461" not in applied
    assert "BOOT_UART=1" in applied and "POWER_OFF_ON_HALT=0" in applied


def test_a_write_with_no_pending_file_is_recorded_as_written(tmp_path):
    r, rec, _ = boot_order(tmp_path, "BOOT_ORDER=0xf461\\n")
    assert r.returncode == 0, r.stderr
    assert rec["boot_order_set"] == "written"


def test_a_config_with_no_boot_order_line_is_recorded_unknown_and_left_alone(tmp_path):
    r, rec, applied = boot_order(tmp_path, "")
    assert r.returncode == 0, r.stderr
    assert rec == {"boot_order_before": "unknown", "boot_order_set": "no"}
    assert applied is None


def test_a_board_already_nvme_first_is_left_alone(tmp_path):
    r, rec, applied = boot_order(tmp_path, "BOOT_ORDER=0xf416\\n")
    assert r.returncode == 0, r.stderr
    assert rec == {"boot_order_before": "0xf416", "boot_order_set": "already"}
    assert applied is None


@pytest.mark.parametrize("env", [{"READ_FAILS": "1"}, {"APPLY_FAILS": "1"}])
def test_a_failure_is_recorded_and_never_stops_the_run(tmp_path, env):
    # The disk is written by then: stopping would lose the record and its passphrase.
    r, rec, _ = boot_order(tmp_path, "BOOT_ORDER=0xf461\\n", **env)
    assert r.returncode == 0, r.stderr
    assert rec["boot_order_set"] == "no"
    assert "warning:" in r.stderr


def test_the_boot_order_runs_after_the_build_on_the_ssh_target_only():
    src = SCRIPT.read_text()
    block = src[src.index('if [ -n "$PAYLOAD_DIR" ]; then'):]
    block = block[:block.index("\nfi\n")]
    assert block.index("build_on_this_machine") < block.index("set_boot_order_nvme_first")
    assert "RECORD boot_order_set not-on-this-machine" in src


def test_the_ssh_target_run_records_the_board_serial_and_nvme_model():
    src = SCRIPT.read_text()
    block = src[src.index('if [ -n "$PAYLOAD_DIR" ]; then'):]
    block = block[:block.index("\nfi\n")]
    assert "/proc/device-tree/serial-number" in block
    assert 'echo "RECORD serial ${sn:-UNKNOWN}"' in block
    assert 'echo "RECORD nvme_model ${nm:-UNKNOWN}"' in block
    assert '"serial[text]=$(field serial)"' in src
