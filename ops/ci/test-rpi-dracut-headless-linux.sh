#!/usr/bin/env bash
# ops/ci/test-rpi-dracut-headless-linux.sh: run the Pi builder's Ubuntu 26.04
# headless-unlock step (ops/rpi-base-image/dracut/03b-headless-unlock.sh)
# against a real dracut, and read the initramfs it builds.
#
# Runs inside an ubuntu:26.04 container (docker), so nothing on the machine
# running it changes: it installs dracut, dracut-network, dropbear-bin,
# systemd-cryptsetup and a kernel (the raspi kernel on arm64, whose onboard NIC
# driver is macb; the generic kernel elsewhere, with e1000e), writes a LUKS
# root's dracut configuration as the 26.04 encryption step (03) does, lays out
# /boot/firmware as flash-kernel's pi-try method does (os_prefix current/ and
# new/), and runs the step whole, with flash-kernel (Pi-only) replaced by its
# pi-try copy to new/. It checks that the tryboot copy (new/) holds the
# goat-dropbear module, dropbear, the unit enabled, goat-unlock, the host key,
# the operator key and root's /bin/sh login, and that only new/cmdline.txt
# gets the network words, while current/ (no unlock yet) is reported and left
# as it is; then, with new/ validated into current/, that a second run keeps
# the host key and reports current/ with the unlock; that a stale new/ is
# refused; and runs goat-unlock against a passphrase request.
# The key is made here with ssh-keygen; it is not a real key.
#
# Needs docker. -h prints the usage and does nothing else.
# Exit: 0 pass, 1 a check failed, 2 could not run.
set -euo pipefail

if [ "${1:-}" = -h ] || [ "${1:-}" = --help ]; then
    echo "Usage: $0"
    echo "Runs the 26.04 Pi headless-unlock step against a real dracut in an ubuntu:26.04 container and reads the initramfs back."
    exit 0
fi
command -v docker >/dev/null || { echo "FAIL: docker is not installed" >&2; exit 2; }
here=$(cd "$(dirname "$0")/../.." && pwd)

inside=$(cat <<'INSIDE'
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
case "$(uname -m)" in
    aarch64) kpkg=linux-image-raspi; drv=macb ;;
    *) kpkg=linux-image-generic; drv=e1000e ;;
esac
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends dracut-core dracut-network dropbear-bin \
    systemd systemd-cryptsetup cryptsetup-bin dmsetup openssh-client "$kpkg" >/dev/null 2>&1 \
    || { echo "FAIL: could not install the packages" >&2; exit 2; }
step=/src/ops/rpi-base-image/dracut/03b-headless-unlock.sh
[ -f "$step" ] || { echo "FAIL: $step is missing" >&2; exit 1; }
kver=$(ls /lib/modules | sort -V | tail -1)
[ -f "/boot/vmlinuz-$kver" ] || { echo "FAIL: no /boot/vmlinuz-$kver" >&2; exit 2; }
find "/lib/modules/$kver" -name "$drv.ko*" -print -quit | grep -q . || { echo "FAIL: $kpkg has no $drv module" >&2; exit 2; }
echo "kernel: $kpkg $kver, NIC driver $drv"

# A LUKS root's modules, as the 26.04 encryption step (03) configures them.
printf 'hostonly="no"\nadd_dracutmodules+=" crypt dm rootfs-block systemd-cryptsetup "\n' > /etc/dracut.conf.d/90-luks.conf
uuid=0b1e5e2a-6f0c-4f7e-9a51-3c2d8f4e7a10
mkdir -p /boot/firmware
cmd="console=serial0,115200 console=tty1 root=/dev/mapper/rootfs rootfstype=ext4 rootwait fixrtc quiet rd.luks.name=$uuid=rootfs"
fw=/boot/firmware
# The Pi 5's boot partition as flash-kernel's pi-try method leaves it
# (flash-kernel 3.110ubuntu2.3: migrate-config, functions-piboot migrate):
# os_prefix current/ for a normal boot and new/ for the tryboot boot; the
# top-level copies are no longer read.
printf '[all]\nos_prefix=current/\n\n[tryboot]\nos_prefix=new/\n\n[all]\nkernel=vmlinuz\ninitramfs initrd.img followkernel\ndtparam=watchdog=on\n' > "$fw/config.txt"
mkdir -p "$fw/current"
printf '%s\n' "$cmd" > "$fw/current/cmdline.txt"
echo good > "$fw/current/state"
printf 'stale top-level\n' > "$fw/cmdline.txt"
# current/ before the step: an initramfs without the unlock.
dracut -q -f "$fw/current/initrd.img" "$kver" || { echo "FAIL: dracut did not build the starting image" >&2; exit 2; }
# flash-kernel is Pi-only. Its pi-try method (functions:1242-1290): the
# newest kernel's initramfs and current/'s cmdline.txt go to new/, marked unknown.
cat > /usr/local/sbin/flash-kernel <<'FK'
#!/bin/bash
set -e
fw=/boot/firmware
k=$(ls /lib/modules | sort -V | tail -1)
mkdir -p "$fw/new"
cp "$fw/current/cmdline.txt" "$fw/new/cmdline.txt"
cp "${GOAT_FK_IMAGE:-/boot/initrd.img-$k}" "$fw/new/initrd.img"
echo unknown > "$fw/new/state"
FK
chmod 755 /usr/local/sbin/flash-kernel
# piboot-try-validate after a good tryboot boot (functions-piboot stable_1..3):
# new/ becomes current/.
validate() { rm -rf "${fw:?}/old"; mv "$fw/current" "$fw/old"; mv "$fw/new" "$fw/current"; rm -rf "${fw:?}/old"; echo good > "$fw/current/state"; }
ssh-keygen -q -t ed25519 -N '' -C operator@zagros -f /tmp/op
fail=0
check() { if grep -qE "$2" "$3"; then echo "ok: $1"; else echo "FAIL: $1" >&2; fail=1; fi; }
run_step() { CIP=192.0.2.20 GW=192.0.2.1 MASK=255.255.255.0 NICDRV="$drv" PUBKEY="$1" bash "$step"; }

echo "--- the step, first run: current/ has no unlock yet; new/ is required"
run_step /tmp/op.pub > /tmp/run1 2>&1 || { cat /tmp/run1 >&2; echo "FAIL: the step failed" >&2; exit 1; }
tail -22 /tmp/run1
img="$fw/new/initrd.img"
lsinitrd "$img" > /tmp/list
lsinitrd -m "$img" > /tmp/mods
check "module goat-dropbear" '^goat-dropbear$' /tmp/mods
check "module network" '^network$' /tmp/mods
check "module systemd-cryptsetup" '^systemd-cryptsetup$' /tmp/mods
check "dropbear" ' usr/s?bin/dropbear$' /tmp/list
check "the unit" 'usr/lib/systemd/system/goat-dropbear\.service$' /tmp/list
check "the unit enabled" 'initrd\.target\.wants/goat-dropbear\.service' /tmp/list
check "goat-unlock" ' usr/bin/goat-unlock$' /tmp/list
check "systemd-tty-ask-password-agent" '/systemd-tty-ask-password-agent$' /tmp/list
check "host key" ' etc/dropbear/goat_ed25519_host_key$' /tmp/list
check "authorized_keys" ' root/\.ssh/authorized_keys$' /tmp/list
check "NIC driver $drv" "/$drv\\.ko" /tmp/list
lsinitrd -f root/.ssh/authorized_keys "$img" > /tmp/ak
if grep -qxF "no-port-forwarding,no-agent-forwarding,no-X11-forwarding,command=\"/usr/bin/goat-unlock\" $(cat /tmp/op.pub)" /tmp/ak; then
    echo "ok: the operator key, with the forced command"
else
    echo "FAIL: the operator key" >&2; fail=1
fi
lsinitrd -f etc/passwd "$img" > /tmp/passwd
check "root logs in to /bin/sh, home /root" '^root:x:0:0:[^:]*:/root:/bin/sh$' /tmp/passwd
[ "$(grep -c '^root:' /tmp/passwd)" = 1 ] && echo "ok: one root line" || { echo "FAIL: root lines: $(grep -c '^root:' /tmp/passwd)" >&2; fail=1; }
lsinitrd -f usr/lib/systemd/system/goat-dropbear.service "$img" > /tmp/unit
check "unit runs dropbear with the forced command" '^ExecStart=/usr/sbin/dropbear .*-c /usr/bin/goat-unlock' /tmp/unit
check "new/cmdline.txt" " rd.luks.name=$uuid=rootfs rd.neednet=1 ip=192.0.2.20::192.0.2.1:255.255.255.0::eth0:none$" "$fw/new/cmdline.txt"
[ "$(cat "$fw/current/cmdline.txt")" = "$cmd" ] && echo "ok: current/cmdline.txt unchanged" || { echo "FAIL: current/cmdline.txt changed" >&2; fail=1; }
check "top-level cmdline.txt untouched" '^stale top-level$' "$fw/cmdline.txt"
check "current/ reported without the unlock" 'current/initrd\.img does NOT hold the unlock yet' /tmp/run1
check "the tryboot command" '^ +sudo piboot-try --reboot$' /tmp/run1

echo "--- the step after new/ is validated into current/"
validate
hk1=$(sha256sum /etc/goat/initramfs-ssh/dropbear_ed25519_host_key)
run_step "$(cat /tmp/op.pub)" > /tmp/run2 2>&1 || { cat /tmp/run2 >&2; echo "FAIL: the second run failed" >&2; exit 1; }
[ "$hk1" = "$(sha256sum /etc/goat/initramfs-ssh/dropbear_ed25519_host_key)" ] && echo "ok: host key kept" || { echo "FAIL: host key changed" >&2; fail=1; }
check "current/ reported with the unlock" 'current/initrd\.img holds the unlock' /tmp/run2
[ "$(cat "$fw/new/cmdline.txt")" = "$(cat "$fw/current/cmdline.txt")" ] && echo "ok: new/cmdline.txt as validated, words once" || { echo "FAIL: new/cmdline.txt" >&2; fail=1; }
[ "$(tr ' ' '\n' < "$fw/new/cmdline.txt" | grep -c '^ip=')" = 1 ] && echo "ok: one ip=" || { echo "FAIL: ip= count" >&2; fail=1; }
[ "$(stat -c %a /etc/goat/initramfs-ssh)" = 700 ] && echo "ok: key dir 700" || { echo "FAIL: key dir mode" >&2; fail=1; }

echo "--- the step refuses a stale new/ initramfs"
mv /etc/dracut.conf.d/92-goat-ssh-unlock.conf /tmp/ && dracut -q -f /tmp/stale.img "$kver" && mv /tmp/92-goat-ssh-unlock.conf /etc/dracut.conf.d/
if GOAT_FK_IMAGE=/tmp/stale.img run_step /tmp/op.pub > /tmp/run3 2>&1; then
    echo "FAIL: the step passed with a new/ initramfs that has no dropbear" >&2; fail=1
else
    check "stale new/ refused" 'DO NOT REBOOT' /tmp/run3
    check "the refusal names new/initrd.img" 'new/initrd\.img' /tmp/run3
fi

echo "--- goat-unlock answers a pending request"
mkdir -p /run/systemd/ask-password /tmp/agent
touch /run/systemd/ask-password/ask.goattest
printf '#!/bin/sh\necho answered >> /tmp/agent/calls\nrm -f /run/systemd/ask-password/ask.goattest\n' > /tmp/agent/systemd-tty-ask-password-agent
chmod 755 /tmp/agent/systemd-tty-ask-password-agent
if PATH="/tmp/agent:$PATH" sh /src/ops/rpi-base-image/dracut/modules.d/60goat-dropbear/goat-unlock.sh > /tmp/unlock 2>&1; then
    [ "$(wc -l < /tmp/agent/calls)" = 1 ] && echo "ok: goat-unlock answered once and ended" || { echo "FAIL: agent calls $(wc -l < /tmp/agent/calls)" >&2; fail=1; }
else
    cat /tmp/unlock >&2; echo "FAIL: goat-unlock" >&2; fail=1
fi
exit "$fail"
INSIDE
)
docker run --rm -v "$here:/src:ro" ubuntu:26.04 bash -c "$inside"
