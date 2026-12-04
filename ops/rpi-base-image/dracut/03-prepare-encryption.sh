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
#   2. points fstab and cmdline.txt at /dev/mapper/rootfs, and has the next
#      boot stop in the initramfs with a shell (rd.break=initqueue rd.shell
#      SYSTEMD_SULOGIN_FORCE=1: Ubuntu's root account is locked, and dracut's
#      shell asks for root's password unless that is set);
#   3. rebuilds the initramfs with dracut, copies it to /boot/firmware with
#      flash-kernel, and reads it back.
# The helper (helper-scripts/encrypt-rootfs.sh) encrypts the root in place
# from that shell and takes the shell off the command line again.
#
# Usage: sudo bash 03-prepare-encryption.sh
set -euo pipefail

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
install_items+=" /usr/sbin/cryptsetup /usr/sbin/e2fsck /usr/sbin/resize2fs /usr/sbin/blkid /usr/bin/mount /usr/bin/sync "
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
    local cmdline=/boot/firmware/cmdline.txt
    [ -f "$cmdline" ] || { error "no $cmdline"; exit 1; }
    prepare_cmdline "$cmdline"
    ok "cmdline.txt: root=/dev/mapper/rootfs, and the next boot stops in the initramfs"

    local kver initrd
    kver=$(uname -r)
    initrd="/boot/initrd.img-$kver"
    info "Rebuilding the initramfs with dracut..."
    dracut -f "$initrd" "$kver"
    flash-kernel
    initrd_carries "$initrd" || exit 1
    ok "The initramfs carries cryptsetup, e2fsck, resize2fs and bash"

    cat <<NEXT

Preparation complete. Next, at the HDMI console and USB keyboard:
  1. sudo reboot: the Pi stops in dracut's shell
  2. mkdir -p /mnt/boot && mount -t vfat $boot_part /mnt/boot
  3. bash /mnt/boot/dracut/helper-scripts/encrypt-rootfs.sh
     (set the passphrase: it stays as the recovery slot; about 40 minutes
     for a small drive, hours for a large one: do not power off)
  4. after its reboot, type the passphrase when systemd asks for it
NEXT
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    main "$@"
fi
