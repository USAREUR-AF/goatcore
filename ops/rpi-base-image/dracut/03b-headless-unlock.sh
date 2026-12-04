#!/usr/bin/env bash
set -euo pipefail

# =============================================================
# dracut/03b-headless-unlock.sh: step 03b (headless unlock) for Ubuntu 26.04
# SSH into the initramfs to type the LUKS passphrase, so a Pi with
# no console can be unlocked over the network at every boot.
#
# 26.04's raspi image builds its initramfs with dracut and opens
# LUKS with systemd-cryptsetup, so this is the 26.04 form of
# ../03b-headless-dropbear-unlock.sh (the 24.04 step, on
# dropbear-initramfs and initramfs-tools). Ubuntu 26.04 packages no
# dracut SSH module, so this step installs goat's own,
# modules.d/60goat-dropbear (beside this file): dropbear in the
# initramfs, started once the network is up and stopped before the
# switch to the real root. Its one login is the operator's key, and
# every login runs goat-unlock, which answers systemd-cryptsetup's
# prompt (systemd-tty-ask-password-agent) and nothing else: no
# shell, no port forwarding. The console prompt stays as it is.
#
# What it writes:
#   /usr/lib/dracut/modules.d/60goat-dropbear/   the module
#   /etc/goat/initramfs-ssh/                     (700, root)
#     dropbear_ed25519_host_key  the initramfs's own host key (600),
#                                made once and kept on a re-run so
#                                the client's known_hosts stays valid
#     authorized_keys            PUBKEY with the forced command (600)
#   /etc/dracut.conf.d/92-goat-ssh-unlock.conf   network + goat-dropbear
#                                                + the NIC driver
# Then it rebuilds the initramfs of every installed kernel, runs
# flash-kernel, and REFUSES to go on unless the initramfs the next
# boot loads (config.txt's initramfs line and os_prefix: new/, the
# tryboot copy, under 26.04's piboot-try) holds dropbear, the unit
# enabled, goat-unlock, the host key, the NIC driver and exactly this
# authorized_keys. Only then does it write
#   cmdline.txt                  rd.neednet=1 and the static ip=, in the
#                                copy that boot reads (new/ under pi-try;
#                                current/ is left as it is)
# (one line, through a temp file moved in only after a whole write).
#
# The host key sits unencrypted in the initramfs on the boot
# partition, as dropbear-initramfs's does on 24.04: it is a separate
# key from the running system's, for this one purpose.
#
# Parameters (env vars, all required unless noted), as the 24.04 step:
#   CIP     the Pi's address in the initramfs             e.g. 192.0.2.20
#   GW      default gateway                               e.g. 192.0.2.1
#   MASK    dotted netmask                                e.g. 255.255.255.0
#   PUBKEY  operator SSH public key: the one line, or a path to a .pub
#           file holding one line. No options before the key: this step
#           sets its own.
#   NIC     initramfs network interface  (default: eth0, the Pi 5 onboard NIC)
#   NICDRV  its kernel driver module     (default: macb, the Pi 5 onboard NIC)
#
# Usage:
#   sudo CIP=192.0.2.20 GW=192.0.2.1 MASK=255.255.255.0 \
#        PUBKEY="$(cat ~/.ssh/id_ed25519.pub)" \
#        bash 03b-headless-unlock.sh
# Then reboot, and from the workstation: ssh -p 22 root@<CIP>, and
# type the passphrase once.
#
# GOAT_TEST_ROOT is for tests/test_rpi_dracut_headless.py only: a
# directory every path this step writes or reads is taken under.
# =============================================================

info()  { printf '> %s\n' "$*"; }
step()  { printf '\n=== %s ===\n' "$*"; }
ok()    { printf '[ok] %s\n' "$*"; }
error() { printf '[error] %s\n' "$*" >&2; }

SSH_PORT=22
MODULE_NAME=60goat-dropbear
UNLOCK_CMD=/usr/bin/goat-unlock

# Print at most 40 printable characters of a refused value.
shown() { printf '%s' "${1:0:40}" | tr -cd '[:print:]'; }

# The PUBKEY value (a key line or a .pub path) -> the one key line, on stdout.
# Refuses a private key, more than one key, options before the key, and any
# character that is not in a key or a plain comment. Nothing of a private key
# is printed.
pubkey_line() {
    local v="$1" line n shown_line
    local re_type='(ssh-ed25519|ssh-rsa|ecdsa-sha2-nistp(256|384|521)|sk-ssh-ed25519@openssh\.com|sk-ecdsa-sha2-nistp256@openssh\.com)'
    local re_after_opts="[ ,\"]${re_type} [A-Za-z0-9+/]"
    local re_key="^${re_type} [A-Za-z0-9+/]+={0,3}( [^ ].{0,199})?\$"
    if [ -f "$v" ]; then
        v="$(cat -- "$v")" || { error "cannot read the PUBKEY file"; return 1; }
        shown_line="(the file's line)"
    fi
    case "$v" in
        *"PRIVATE KEY"*) error "PUBKEY is a private key: give the public key (.pub)"; return 1 ;;
    esac
    # Lines with anything on them; a trailing newline is not a second key.
    n="$(printf '%s\n' "$v" | grep -c '[^[:space:]]' || true)"
    if [ "$n" -ne 1 ]; then
        error "PUBKEY holds ${n} lines: give exactly one key (one line)"
        return 1
    fi
    line="$(printf '%s\n' "$v" | grep '[^[:space:]]')"
    # A file's content is not echoed: root may have been pointed at any file.
    [ -n "${shown_line:-}" ] || shown_line="'$(shown "$line")...'"
    if ! [[ $line =~ ^${re_type}\  ]] && [[ $line =~ $re_after_opts ]]; then
        error "PUBKEY has options before the key: give the key line alone (this step sets its own options)"
        return 1
    fi
    case "$line" in
        *[!A-Za-z0-9\ @._+=:,/-]*)
            error "PUBKEY has characters a key line does not: $shown_line"
            return 1 ;;
    esac
    if ! [[ $line =~ $re_key ]] \
        || { command -v ssh-keygen >/dev/null && ! ssh-keygen -l -f /dev/stdin <<< "$line" >/dev/null 2>&1; }; then
        error "PUBKEY does not look like an SSH public key line: $shown_line"
        return 1
    fi
    printf '%s\n' "$line"
}

is_ipv4() {
    local o
    [[ $1 =~ ^[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}$ ]] || return 1
    for o in ${1//./ }; do [ "$((10#$o))" -le 255 ] || return 1; done
}

# The kernel/dracut ip= word for a static address on one interface.
ip_word() { printf 'ip=%s::%s:%s::%s:none' "$1" "$2" "$3" "$4"; }

# Write <content> to <file> through a temp file in the same directory, moved
# over the file only once the whole write succeeded.
write_file() {
    local f="$1" content="$2" mode="$3" tmp
    tmp="$(mktemp "$f.goat.XXXXXX")" || { error "cannot write in $(dirname "$f")"; return 1; }
    if printf '%s' "$content" > "$tmp" && chmod "$mode" "$tmp" && mv -f -- "$tmp" "$f"; then
        return 0
    fi
    rm -f -- "$tmp"
    error "writing $f failed; it is unchanged"
    return 1
}

# cmdline.txt: one line. Drop every rd.neednet= and ip= word, keep every other
# word in order, and add rd.neednet=1 and <ip word>. A second run changes
# nothing.
headless_cmdline() {
    local f="$1" ipw="$2" w out=""
    local -a words
    if [ "$(grep -c '[^[:space:]]' "$f" || true)" -ne 1 ]; then
        error "$f is not one line: the firmware reads only the first; fix it by hand first"
        return 1
    fi
    # The one line with words on it (a blank line before it is dropped).
    read -r -a words <<< "$(grep -m1 '[^[:space:]]' "$f")"
    for w in "${words[@]}"; do
        case "$w" in
            rd.neednet=*|ip=*) ;;
            *) out="$out $w" ;;
        esac
    done
    out="${out# } rd.neednet=1 $ipw"
    write_file "$f" "$out"$'\n' 0644
}

dracut_conf() {
    cat <<CONF
# goat (ops/rpi-base-image/dracut/03b-headless-unlock.sh): SSH in the
# initramfs to answer the LUKS passphrase prompt (module 60goat-dropbear),
# with the network up and the NIC's driver on board.
add_dracutmodules+=" network goat-dropbear "
add_drivers+=" $1 "
CONF
}

# The image's listing (lsinitrd) must name every piece; its authorized_keys
# must be the one written here.
initramfs_has_unlock() {
    local img="$1" akeys="$2" drv="$3" list fail=0 name pat in_img
    list="$(lsinitrd "$img" 2>/dev/null)" || { error "cannot list $img"; return 1; }
    while IFS='|' read -r name pat; do
        if grep -qE "$pat" <<< "$list"; then
            ok "present: $name"
        else
            error "MISSING from $img: $name"
            fail=1
        fi
    done <<EOF
dropbear|[ /]usr/s?bin/dropbear\$| s?bin/dropbear\$
the unit goat-dropbear.service|/systemd/system/goat-dropbear\.service\$
the unit enabled in initrd.target|/initrd\.target\.wants/goat-dropbear\.service( |\$)
goat-unlock|[ /]usr/bin/goat-unlock\$
systemd-tty-ask-password-agent|/systemd-tty-ask-password-agent\$
the host key|[ /]etc/dropbear/goat_ed25519_host_key\$
authorized_keys|[ /]root/\.ssh/authorized_keys\$
NIC driver ($drv)|/${drv}\.ko(\.[a-z]+)?\$
EOF
    in_img="$(lsinitrd -f root/.ssh/authorized_keys "$img" 2>/dev/null || true)"
    if [ "$in_img" = "$(cat "$akeys")" ]; then
        ok "authorized_keys in the image is this step's key"
    else
        error "authorized_keys in $img is not $akeys"
        fail=1
    fi
    return "$fail"
}

main() {
R="${GOAT_TEST_ROOT:-}"
NIC="${NIC:-eth0}"
NICDRV="${NICDRV:-macb}"
CIP="${CIP:-}"
GW="${GW:-}"
MASK="${MASK:-}"
PUBKEY="${PUBKEY:-}"

missing=0
for v in CIP GW MASK PUBKEY; do
    if [ -z "${!v}" ]; then
        error "Required parameter ${v} is not set."
        missing=1
    fi
done
if [ "$missing" -ne 0 ]; then
    echo ""
    echo "  Example:"
    echo "    sudo CIP=192.0.2.20 GW=192.0.2.1 MASK=255.255.255.0 \\"
    echo "         PUBKEY=\"\$(cat ~/.ssh/id_ed25519.pub)\" \\"
    echo "         bash 03b-headless-unlock.sh"
    exit 1
fi
for v in CIP GW MASK; do
    is_ipv4 "${!v}" || { error "${v} is not a dotted IPv4 address: '$(shown "${!v}")'"; exit 1; }
done
[[ $NIC =~ ^[A-Za-z0-9_.-]{1,15}$ ]] || { error "NIC is not an interface name: '$(shown "$NIC")'"; exit 1; }
[[ $NICDRV =~ ^[A-Za-z0-9_-]{1,64}$ ]] || { error "NICDRV is not a kernel module name: '$(shown "$NICDRV")'"; exit 1; }
KEYLINE="$(pubkey_line "$PUBKEY")" || exit 1

if [ "$(id -u)" -ne 0 ]; then
    error "Run as root (sudo ... bash 03b-headless-unlock.sh)"
    exit 1
fi
# shellcheck disable=SC1091 # the Pi's os-release
VERSION_ID="$(. "$R/etc/os-release" 2>/dev/null && printf '%s' "${VERSION_ID:-}")" || VERSION_ID=""
if [ "$VERSION_ID" != 26.04 ] || ! command -v dracut >/dev/null; then
    error "This is the Ubuntu 26.04 (dracut) step; this system is '${VERSION_ID:-unknown}'. On 24.04 run ../03b-headless-dropbear-unlock.sh"
    exit 1
fi
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC="$HERE/modules.d/$MODULE_NAME"
for f in module-setup.sh goat-dropbear.service goat-unlock.sh; do
    [ -f "$SRC/$f" ] || { error "$SRC/$f is missing: copy the whole dracut/ directory"; exit 1; }
done
# The firmware's files: config.txt's os_prefix decides which copies it reads.
# On 26.04 the Pi 5 boots by flash-kernel's pi-try method (piboot-try):
# current/ for a normal boot, new/ for the tryboot boot.
BOOTFILES="$HERE/lib/boot-files.sh"
[ -f "$BOOTFILES" ] || { error "$BOOTFILES is missing: copy the whole dracut/ directory"; exit 1; }
# shellcheck source=/dev/null # the shared helper, checked on its own
. "$BOOTFILES"
BOOTDIR="$R/boot/firmware"
[ -f "$BOOTDIR/config.txt" ] || BOOTDIR="$R/boot"
# Each copy of file $1 the firmware reads, one "<role> <absolute path>" a
# line, role tryboot (os_prefix under [tryboot]), all (under [all]) or top
# (no os_prefix); non-zero if config.txt cannot be read. The one call into
# the shared helper.
_boot_files() { firmware_files "$BOOTDIR" "$1"; }
CMDLINES="$(_boot_files cmdline.txt)" || { error "cannot read $BOOTDIR/config.txt"; exit 1; }
have_cmdline=0
while read -r _ c; do
    [ -n "${c:-}" ] && [ -f "$c" ] || continue
    have_cmdline=1
    grep -qE '(^| )rd\.luks\.(name|uuid)=' "$c" \
        || info "$c names no LUKS root yet (rd.luks.name=): the unlock is used once the root is encrypted"
done <<< "$CMDLINES"
[ "$have_cmdline" = 1 ] || { error "no cmdline.txt the firmware reads: $(awk '{printf "%s ", $2}' <<< "$CMDLINES")"; exit 1; }

step "Step 1/6: dropbear and dracut's network module"
need=""
for p in dropbear-bin dracut-network; do
    [ "$(dpkg-query -W -f='${Status}' "$p" 2>/dev/null || true)" = "install ok installed" ] || need="$need $p"
done
if [ -n "$need" ]; then
    info "Installing:$need"
    apt-get update -qq
    # shellcheck disable=SC2086 # package names, checked above
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends $need
fi
ok "dropbear-bin and dracut-network installed"

step "Step 2/6: The goat-dropbear dracut module and its keys"
MODDIR="$R/usr/lib/dracut/modules.d/$MODULE_NAME"
mkdir -p "$MODDIR"
chmod 0755 "$MODDIR"
install -m 0755 "$SRC/module-setup.sh" "$MODDIR/module-setup.sh"
install -m 0755 "$SRC/goat-unlock.sh" "$MODDIR/goat-unlock.sh"
install -m 0644 "$SRC/goat-dropbear.service" "$MODDIR/goat-dropbear.service"
ok "module installed in $MODDIR"

KEYDIR="$R/etc/goat/initramfs-ssh"
HOSTKEY="$KEYDIR/dropbear_ed25519_host_key"
AKEYS="$KEYDIR/authorized_keys"
mkdir -p "$R/etc/goat"
umask 077
mkdir -p "$KEYDIR"
chmod 0700 "$KEYDIR"
if [ -s "$HOSTKEY" ] && dropbearkey -y -f "$HOSTKEY" >/dev/null 2>&1; then
    ok "host key kept: $HOSTKEY (known_hosts stays valid)"
else
    NEWKEY="$KEYDIR/.host_key.new"
    rm -f -- "$NEWKEY"
    dropbearkey -t ed25519 -f "$NEWKEY" >/dev/null
    chmod 0600 "$NEWKEY"
    mv -f -- "$NEWKEY" "$HOSTKEY"
    ok "host key made: $HOSTKEY"
fi
chmod 0600 "$HOSTKEY"
# The key's only use: answer the passphrase prompt (dropbear -c forces the same).
write_file "$AKEYS" "no-port-forwarding,no-agent-forwarding,no-X11-forwarding,command=\"$UNLOCK_CMD\" $KEYLINE"$'\n' 0600
chown -R 0:0 "$KEYDIR"
umask 022
ok "operator key written to $AKEYS"

step "Step 3/6: dracut configuration"
mkdir -p "$R/etc/dracut.conf.d"
write_file "$R/etc/dracut.conf.d/92-goat-ssh-unlock.conf" "$(dracut_conf "$NICDRV")"$'\n' 0644
ok "Wrote /etc/dracut.conf.d/92-goat-ssh-unlock.conf"

step "Step 4/6: Rebuild the initramfs of every installed kernel"
built=0
for k in "$R"/boot/vmlinuz-*; do
    [ -f "$k" ] || continue
    kver="${k##*/vmlinuz-}"
    if [ ! -d "$R/lib/modules/$kver" ]; then
        info "skipped $kver: no /lib/modules/$kver"
        continue
    fi
    info "dracut: $kver"
    dracut -f "$R/boot/initrd.img-$kver" "$kver"
    built=$((built + 1))
done
[ "$built" -gt 0 ] || { error "no kernel with modules in $R/boot (vmlinuz-*)"; exit 1; }
# The Pi path: dracut does not copy the image to /boot/firmware itself.
flash-kernel
ok "$built initramfs rebuilt; flash-kernel ran"

# Fail closed. A reboot whose loaded initramfs lacks any piece leaves a
# console-less Pi waiting at a prompt nobody can reach. Check the image the
# BOOTLOADER loads, not /boot/initrd.img-<kver>.
step "Step 5/6: Fail-closed check of every initramfs the bootloader loads"
INITRD_NAME="$(grep -oE '^[[:space:]]*initramfs[[:space:]]+[^[:space:]]+' "$BOOTDIR/config.txt" 2>/dev/null | awk '{print $2}' | tail -1 || true)"
INITRD_NAME="${INITRD_NAME:-initrd.img}"
case "$INITRD_NAME" in */*|..) error "config.txt names the initramfs '$(shown "$INITRD_NAME")'"; exit 1 ;; esac
# Which copy must hold the unlock. Ubuntu 26.04 boots the Pi 5 by
# flash-kernel's pi-try method (piboot-try 1.1ubuntu0.1, flash-kernel
# 3.110ubuntu2.3): config.txt boots current/ normally and new/ on a tryboot
# (migrate-config:3-11); flash-kernel writes the new image to new/ only and
# marks it unknown (functions:1242-1289); current/ becomes that image only
# after a tryboot of new/ reaches multi-user.target and piboot-try-validate
# swaps it in (functions-piboot:462-468). So the tryboot copy is the one this
# step can make safe and REQUIRES; current/ is reported. With no tryboot copy,
# every copy the firmware reads (top level, or current/ alone) is required.
LOADED_ALL="$(_boot_files "$INITRD_NAME")" || { error "cannot read $BOOTDIR/config.txt"; exit 1; }
PITRY=0
grep -q '^tryboot ' <<< "$LOADED_ALL" && PITRY=1
unsafe=0
CURRENT_SAFE=""
while read -r role LOADED; do
    [ -n "${LOADED:-}" ] || continue
    if [ "$PITRY" = 1 ] && [ "$role" != tryboot ]; then
        info "Normal boot loads: $LOADED (reported, not required: it gets this step's image only after a validated tryboot)"
        if [ -f "$LOADED" ] && initramfs_has_unlock "$LOADED" "$AKEYS" "$NICDRV" >/dev/null 2>&1; then
            ok "$LOADED holds the unlock"
            CURRENT_SAFE="${CURRENT_SAFE:-yes}"
        else
            info "$LOADED does NOT hold the unlock yet: a normal boot of it needs the console"
            CURRENT_SAFE=no
        fi
        continue
    fi
    info "Bootloader loads ($role): $LOADED (per $BOOTDIR/config.txt)"
    if [ ! -f "$LOADED" ]; then
        error "The initramfs the bootloader loads ($LOADED) does not exist."
        unsafe=1
    elif ! initramfs_has_unlock "$LOADED" "$AKEYS" "$NICDRV"; then
        error "Read it:  lsinitrd $LOADED | grep -E 'dropbear|goat|authorized_keys|$NICDRV'"
        unsafe=1
    fi
done <<< "$LOADED_ALL"
if [ "$unsafe" -ne 0 ]; then
    echo ""
    error "The initramfs the next boot loads is not safe to boot headless. DO NOT REBOOT:"
    error "the Pi would wait at a prompt nobody can reach."
    error "If /boot/initrd.img-<kver> has the pieces, the firmware copy is stale: run flash-kernel, then this step again."
    exit 1
fi

# The command line last: a step that stopped above leaves it as it was.
step "Step 6/6: The kernel command line: the network up in the initramfs"
# Under pi-try only the tryboot copy (new/cmdline.txt) changes: current/
# boots with its own cmdline.txt and initramfs (no dropbear yet), and a
# failed tryboot falls back to it (functions-piboot:416-423), so it stays as
# it was. new/ becomes current/ at validation, words included, and
# flash-kernel copies current/cmdline.txt to new/ on every later run
# (functions:1261).
IPW="$(ip_word "$CIP" "$GW" "$MASK" "$NIC")"
CMDLINES="$(_boot_files cmdline.txt)" || { error "cannot read $BOOTDIR/config.txt"; exit 1; }
wrote=0
while read -r role c; do
    [ -n "${c:-}" ] || continue
    if [ "$PITRY" = 1 ] && [ "$role" != tryboot ]; then
        info "$c left as it is (the normal boot's; it has no SSH unlock until a validated tryboot)"
        continue
    fi
    [ -f "$c" ] || { error "$c not found: run flash-kernel, then this step again"; exit 1; }
    headless_cmdline "$c" "$IPW"
    ok "$c: rd.neednet=1 $IPW"
    wrote=1
done <<< "$CMDLINES"
[ "$wrote" = 1 ] || { error "no cmdline.txt written"; exit 1; }

HOSTPUB="$(dropbearkey -y -f "$HOSTKEY" | grep -E '^(ssh-|ecdsa-)' | awk '{print $1, $2}')"
echo ""
echo "========================================="
if [ "$PITRY" = 1 ]; then
    ok "Headless unlock verified in the tryboot copy (new/). Boot it with a tryboot:"
    echo ""
    echo "    sudo piboot-try --reboot"
    echo ""
    echo "  NOT a plain reboot: that boots current/ first, and current/ $( [ "$CURRENT_SAFE" = yes ] && echo 'holds the unlock, but a plain reboot still boots twice' || echo 'has no SSH unlock: console only')."
    echo "  (piboot-try --reboot: new/ marked trying, then reboot \"<partition> tryboot\";"
    echo "  piboot-try 1.1ubuntu0.1, functions-piboot:406-411.)"
    echo "  Unlock the tryboot over SSH so it reaches multi-user.target: piboot-try-validate"
    echo "  then makes new/ the current/ copy. If the tryboot fails, is interrupted or the"
    echo "  Pi restarts before that, it boots current/ and marks new/ bad: unlock at the"
    echo "  CONSOLE, then 'sudo piboot-try --reset-new' and this step again."
    echo "  A kernel update before validation rewrites new/: run this step again after it."
else
    ok "Headless unlock verified. Safe to reboot."
fi
echo ""
echo "  At boot the Pi waits for the disk passphrase, with SSH on ${CIP}:${SSH_PORT}."
echo "  From your workstation:"
echo "    ssh -p ${SSH_PORT} -o HostKeyAlias=${CIP}-initramfs root@${CIP}"
echo "  then type the passphrase once; boot continues and the session closes."
echo "  The login runs only the unlock: no shell. The console prompt still works."
echo ""
echo "  The initramfs has its own host key. Pin it (it is kept on a re-run):"
echo "    echo '${CIP}-initramfs ${HOSTPUB}' >> ~/.ssh/known_hosts"
echo "========================================="
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    main "$@"
fi
