#!/usr/bin/env bash
# ops/ci/test-rpi-dracut-linux.sh: build a real initramfs with the Pi builder's
# Ubuntu 26.04 step 03 (ops/rpi-base-image/dracut/03-prepare-encryption.sh)
# and read it back.
#
# Runs inside an ubuntu:26.04 container (docker), so nothing on the machine
# running it changes: it installs dracut, cryptsetup and a kernel (the raspi
# kernel on arm64, where CI runs it; the generic kernel elsewhere), writes the
# step's dracut configuration, builds the initramfs for that kernel with it,
# and checks with lsinitrd that it holds the crypt and systemd-cryptsetup
# modules, dm-crypt, and the tools the in-place encryption runs from its
# shell. Then it runs the step's command-line and fstab changes on the raspi
# image's own files, twice.
#
# Needs docker. -h prints the usage and does nothing else.
# Exit: 0 pass, 1 a check failed, 2 could not run.
set -euo pipefail

if [ "${1:-}" = -h ] || [ "${1:-}" = --help ]; then
    echo "Usage: $0"
    echo "Builds an initramfs with the 26.04 Pi step 03's dracut configuration in an ubuntu:26.04 container and reads it back."
    exit 0
fi
command -v docker >/dev/null || { echo "FAIL: docker is not installed" >&2; exit 2; }
here=$(cd "$(dirname "$0")/../.." && pwd)

inside=$(cat <<'INSIDE'
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
case "$(uname -m)" in aarch64) kpkg=linux-image-raspi ;; *) kpkg=linux-image-generic ;; esac
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends dracut-core cryptsetup-bin systemd-cryptsetup dmsetup e2fsprogs "$kpkg" >/dev/null 2>&1 \
    || { echo "FAIL: could not install the packages" >&2; exit 2; }
. /src/ops/rpi-base-image/dracut/03-prepare-encryption.sh
dracut_conf > /etc/dracut.conf.d/90-goat-luks.conf
kver=$(ls /lib/modules | sort -V | tail -1)
echo "kernel: $kpkg $kver"
dracut -q -f /tmp/initrd.img "$kver" 2>/tmp/dracut.err || { cat /tmp/dracut.err >&2; echo "FAIL: dracut did not build the initramfs" >&2; exit 1; }
lsinitrd /tmp/initrd.img > /tmp/list
lsinitrd -m /tmp/initrd.img > /tmp/mods
fail=0
check() { if grep -qE "$2" "$3"; then echo "ok: $1"; else echo "FAIL: $1" >&2; fail=1; fi; }
check "module crypt" '^crypt$' /tmp/mods
check "module systemd-cryptsetup" '^systemd-cryptsetup$' /tmp/mods
check "dm-crypt" 'dm-crypt\.ko' /tmp/list
check "cryptsetup" ' usr/sbin/cryptsetup$' /tmp/list
check "e2fsck" ' usr/sbin/e2fsck$' /tmp/list
check "resize2fs" ' usr/sbin/resize2fs$' /tmp/list
check "systemd-cryptsetup" 'systemd-cryptsetup$' /tmp/list
check "bash, the helper's shell" ' usr/bin/bash$' /tmp/list
# The step's own read-back, under the step's pipefail, against the real lister.
if initrd_carries /tmp/initrd.img; then echo "ok: the step's read-back passes"; else echo "FAIL: the step's read-back" >&2; fail=1; fi
if grep -qE '^fips$' /tmp/mods; then echo "FAIL: the fips module is in (the raspi kernel has no CONFIG_CRYPTO_FIPS)" >&2; fail=1; else echo "ok: no fips module"; fi
printf '%s\n' "console=serial0,115200 multipath=off dwc_otg.lpm_enable=0 console=tty1 root=LABEL=writable rootfstype=ext4 rootwait fixrtc quiet splash" > /tmp/cmdline.txt
printf 'LABEL=writable\t/\text4\tdiscard,errors=remount-ro\t0\t1\nLABEL=system-boot\t/boot/firmware\tvfat\tdefaults\t0\t1\n' > /tmp/fstab
prepare_cmdline /tmp/cmdline.txt; prepare_cmdline /tmp/cmdline.txt
prepare_fstab /tmp/fstab; prepare_fstab /tmp/fstab
check "cmdline root" ' root=/dev/mapper/rootfs ' /tmp/cmdline.txt
check "cmdline shell" 'rd.break=initqueue rd.shell SYSTEMD_SULOGIN_FORCE=1$' /tmp/cmdline.txt
check "fstab root" '^/dev/mapper/rootfs	/	' /tmp/fstab
exit "$fail"
INSIDE
)
docker run --rm -v "$here:/src:ro" ubuntu:26.04 bash -c "$inside"
