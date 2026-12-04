#!/usr/bin/env bash
# ops/rpi-base-image/dracut/03-prepare-encryption.sh: step 03 for Ubuntu 26.04.
#
# Run ON THE PI, booted from the NVMe, before the reboot into the initramfs.
# 26.04's raspi image builds its initramfs with dracut and opens LUKS with
# systemd-cryptsetup, so this is the 26.04 form of ../03-prepare-encryption.sh
# (the 24.04 step, on initramfs-tools). It:
#   1. installs cryptsetup and writes /etc/dracut.conf.d/90-goat-luks.conf:
#      the crypt and systemd-cryptsetup modules, a generic image (every
#      crypto module, as the 24.04 step's MODULES=most), and the tools the
#      encryption runs from the initramfs's shell;
#   2. points fstab at /dev/mapper/rootfs;
#   3. rebuilds the initramfs with dracut and copies it to /boot/firmware with
#      flash-kernel;
#   4. points the next boot's cmdline.txt at /dev/mapper/rootfs and has that
#      boot stop in the initramfs with a shell (rd.break=initqueue rd.shell
#      SYSTEMD_SULOGIN_FORCE=1: Ubuntu's root account is locked, and dracut's
#      shell asks for root's password unless that is set), then reads the next
#      boot's files back and refuses unless both hold the change.
# The next boot's files: on a Pi 5, 26.04's flash-kernel is piboot-try's pi-try
# method, which keeps the boot files under config.txt's os_prefix: current/
# (what the firmware boots) and new/ (what the next tryboot boots, where
# flash-kernel writes). The step changes new/ only, after flash-kernel (which
# copies current/cmdline.txt over new/'s), so current/ stays the plain root's
# fallback until the encryption. Without os_prefix the files are the
# top-level ones (lib/boot-files.sh).
# The helper (helper-scripts/encrypt-rootfs.sh) encrypts the root in place
# from that shell and takes the shell off the command line again.
#
# Usage: sudo bash 03-prepare-encryption.sh
set -euo pipefail
# shellcheck source=lib/boot-files.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/boot-files.sh"

info()  { printf '[info] %s\n' "$*"; }
ok()    { printf '[ok] %s\n' "$*"; }
error() { printf '[error] %s\n' "$*" >&2; }

# The dracut configuration this step writes.
dracut_conf() {
    cat <<'CONF'
# goat (ops/rpi-base-image/dracut/03-prepare-encryption.sh): the root is LUKS2,
# opened by systemd-cryptsetup; the in-place encryption runs from this
# initramfs's shell, so the image carries its tools.
hostonly="no"
add_dracutmodules+=" bash crypt dm rootfs-block systemd-cryptsetup "
add_drivers+=" dm-crypt dm-mod "
install_items+=" /usr/sbin/cryptsetup /usr/sbin/e2fsck /usr/sbin/resize2fs /usr/sbin/blkid /usr/bin/mount /usr/bin/sync /usr/bin/od "
CONF
}

# The initramfs holds the encryption's tools and bash (the helper's shell).
# The listing is saved first: a reader that stops at its first match would
# break lsinitrd's pipe, which pipefail reads as a failure.
initrd_carries() {
    local initrd="$1" list tool rc=0
    list=$(mktemp)
    lsinitrd "$initrd" > "$list" || { rm -f "$list"; echo "[error] lsinitrd could not read $initrd" >&2; return 1; }
    for tool in usr/sbin/cryptsetup usr/sbin/e2fsck usr/sbin/resize2fs usr/bin/bash; do
        grep -q " $tool\$" "$list" || { echo "[error] $tool is not in $initrd" >&2; rc=1; }
    done
    rm -f "$list"
    return "$rc"
}

# The command line holds the mapping's root and the initramfs shell.
cmdline_ready() {
    local f="$1" w rc=0
    for w in root=/dev/mapper/rootfs rd.break=initqueue rd.shell SYSTEMD_SULOGIN_FORCE=1; do
        grep -qw -- "$w" "$f" 2>/dev/null || { error "$f does not hold $w"; rc=1; }
    done
    return "$rc"
}

# The next boot (lib/boot-files.sh) must hold the change: its initramfs the
# tools, its command line the mapping and the shell. Refused otherwise. On a
# pi-try card the files the firmware boots today (current/) are reported on
# their own: unchanged, the plain root's fallback until the encryption.
next_boot_ready() {
    local fw="$1" initrd cmdline rc=0 cur
    initrd="$(boot_next_initrd "$fw")"
    cmdline="$(boot_next_cmdline "$fw")"
    initrd_carries "$initrd" || rc=1
    cmdline_ready "$cmdline" || rc=1
    [ "$rc" = 0 ] || return 1
    ok "The next boot ($initrd, $cmdline) stops in the initramfs, which carries the encryption's tools"
    if [ -n "$(boot_prefix "$fw" tryboot)" ]; then
        cur="$(boot_prefix "$fw" all)"
        info "${cur:-the top-level files}: not yet changed, by design: what the Pi falls back to, the plain root, until the encryption"
    fi
}

# What the operator does next, at the HDMI console and USB keyboard.
next_steps() {
    local fw="$1" boot_part="$2" tb
    tb="$(boot_prefix "$fw" tryboot)"
    if [ -n "$tb" ]; then
        cat <<NEXT

Preparation complete. Next, at the HDMI console and USB keyboard:
  1. sudo piboot-try --reboot (a plain sudo reboot does the same: piboot-try
     starts the tryboot): the Pi boots $tb and stops in dracut's shell.
     If that boot fails before the shell, the Pi falls back to $(boot_prefix "$fw" all),
     unchanged and unencrypted: nothing is lost; run this step again.
  2. mkdir -p /mnt/boot && mount -t vfat $boot_part /mnt/boot
  3. bash /mnt/boot/dracut/helper-scripts/encrypt-rootfs.sh
     (set the passphrase: it stays as the recovery slot; about 40 minutes
     for a small drive, hours for a large one: do not power off)
  4. it reboots into $tb again: type the passphrase when systemd asks for it;
     once the system is up, piboot-try makes $tb the current boot files.
     If that boot is interrupted or fails, the Pi falls back to $(boot_prefix "$fw" all),
     which cannot open the encrypted root: the console only, and the boot
     partition is repaired by hand (copy $tb's files over $(boot_prefix "$fw" all)'s).
NEXT
    else
        cat <<NEXT

Preparation complete. Next, at the HDMI console and USB keyboard:
  1. sudo reboot: the Pi stops in dracut's shell
  2. mkdir -p /mnt/boot && mount -t vfat $boot_part /mnt/boot
  3. bash /mnt/boot/dracut/helper-scripts/encrypt-rootfs.sh
     (set the passphrase: it stays as the recovery slot; about 40 minutes
     for a small drive, hours for a large one: do not power off)
  4. after its reboot, type the passphrase when systemd asks for it
NEXT
    fi
}

# cmdline.txt: the root from the mapping, and a shell before dracut waits for
# it. Other words are kept, in order; a second run changes nothing.
prepare_cmdline() {
    local f="$1" w out=""
    local -a words
    read -r -a words < "$f"
    for w in "${words[@]}"; do
        case "$w" in
            root=*|splash|rd.break=*|rd.shell|SYSTEMD_SULOGIN_FORCE=*) ;;
            *) out="$out $w" ;;
        esac
    done
    printf '%s\n' "${out# } root=/dev/mapper/rootfs rd.break=initqueue rd.shell SYSTEMD_SULOGIN_FORCE=1" > "$f.goat-new"
    mv "$f.goat-new" "$f"
}

# fstab: one root line, from the mapping; every other line kept.
prepare_fstab() {
    local f="$1"
    awk 'BEGIN { OFS = "\t"; line = "/dev/mapper/rootfs\t/\text4\tdefaults\t0\t1" }
         $1 !~ /^#/ && $2 == "/" { if (!done) print line; done = 1; next }
         { print }
         END { if (!done) print line }' "$f" > "$f.goat-new"
    mv "$f.goat-new" "$f"
}

main() {
    if [ "$(id -u)" -ne 0 ]; then
        error "Run as root (sudo bash 03-prepare-encryption.sh)"
        exit 1
    fi
    if ! command -v dracut >/dev/null; then
        error "dracut is not installed: this is the Ubuntu 26.04 step; on 24.04 run ../03-prepare-encryption.sh"
        exit 1
    fi

    info "Installing cryptsetup..."
    apt-get update -qq
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq cryptsetup systemd-cryptsetup dmsetup
    dracut_conf > /etc/dracut.conf.d/90-goat-luks.conf
    ok "Wrote /etc/dracut.conf.d/90-goat-luks.conf"

    local root_source root_part boot_part
    root_source=$(findmnt -n -o SOURCE /)
    if [[ "$root_source" == *nvme* ]]; then
        root_part=/dev/nvme0n1p2; boot_part=/dev/nvme0n1p1
    else
        root_part=/dev/mmcblk0p2; boot_part=/dev/mmcblk0p1
    fi
    ok "Root partition: $root_part"

    prepare_fstab /etc/fstab
    ok "fstab mounts / from /dev/mapper/rootfs"

    local kver fw=/boot/firmware cmdline
    kver=$(uname -r)
    info "Rebuilding the initramfs with dracut..."
    dracut -f "/boot/initrd.img-$kver" "$kver"
    flash-kernel
    cmdline="$(boot_next_cmdline "$fw")"
    [ -f "$cmdline" ] || { error "no $cmdline"; exit 1; }
    prepare_cmdline "$cmdline"
    next_boot_ready "$fw" || exit 1
    next_steps "$fw" "$boot_part"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    main "$@"
fi
