#!/bin/bash
# ops/rpi-base-image/dracut/helper-scripts/encrypt-rootfs.sh: the Ubuntu 26.04
# in-place encryption, run from dracut's shell after
# ../03-prepare-encryption.sh (the 24.04 form is ../../helper-scripts/).
#
# Encrypts the root partition in place with LUKS2 (AES-256-XTS, PBKDF2 at
# 600000 iterations, as the 24.04 helper), with a passphrase, or a key file
# (*.lek in /tmp or on the boot partition). Then it opens the mapping, repairs
# and grows the filesystem, and rewrites the boot partition's cmdline.txt:
# the shell words come off and rd.luks.name=<the LUKS UUID>=rootfs goes on,
# so the next boot asks for the passphrase through systemd and boots.
#
# Usage, in dracut's shell:
#   mkdir -p /mnt/boot && mount -t vfat /dev/nvme0n1p1 /mnt/boot
#   bash /mnt/boot/dracut/helper-scripts/encrypt-rootfs.sh

# cmdline.txt after the encryption: the shell gone, the LUKS root named.
finish_cmdline() {
    local f="$1" uuid="$2" w out=""
    local -a words
    if ! [[ "$uuid" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]]; then
        echo "ERROR: '$uuid' is not a LUKS UUID; $f is unchanged" >&2
        return 1
    fi
    read -r -a words < "$f"
    for w in "${words[@]}"; do
        case "$w" in
            rd.break=*|rd.shell|SYSTEMD_SULOGIN_FORCE=*|rd.luks.name=*=rootfs) ;;
            *) out="$out $w" ;;
        esac
    done
    printf '%s\n' "${out# } rd.luks.name=$uuid=rootfs" > "$f.goat-new"
    mv "$f.goat-new" "$f"
}

main() {
    set -u
    local boot=/mnt/boot root_part key_file="" uuid
    if [ -b /dev/nvme0n1p2 ]; then
        root_part=/dev/nvme0n1p2
    elif [ -b /dev/mmcblk0p2 ]; then
        root_part=/dev/mmcblk0p2
    else
        echo "ERROR: no root partition (nvme0n1p2, mmcblk0p2)"; return 1
    fi
    if [ ! -f "$boot/cmdline.txt" ]; then
        mkdir -p "$boot"
        mount -t vfat "${root_part%2}1" "$boot" || { echo "ERROR: could not mount the boot partition on $boot"; return 1; }
    fi
    local k
    for k in /tmp/*.lek "$boot"/*.lek; do
        [ -f "$k" ] && { key_file=$k; break; }
    done
    if cryptsetup isLuks "$root_part" 2>/dev/null; then
        echo "ERROR: $root_part is already (partly) LUKS. Do not run this again: resume with"
        echo "  cryptsetup reencrypt --resume-only $root_part"
        return 1
    fi
    echo "Root partition: $root_part; $( [ -n "$key_file" ] && echo "key file $key_file" || echo "passphrase (it stays as the recovery slot)")"
    echo "cryptsetup asks 'Are you sure?': the answer is YES, in capitals."
    e2fsck -fy "$root_part"
    resize2fs -M "$root_part"
    local -a key=()
    [ -n "$key_file" ] && key=(--key-file "$key_file")
    cryptsetup reencrypt --new --reduce-device-size=16M \
        --type=luks2 -c aes-xts-plain64 -s 512 -h sha256 \
        --pbkdf pbkdf2 --pbkdf-force-iterations 600000 \
        --use-urandom "${key[@]}" "$root_part"
    cryptsetup isLuks "$root_part" || { echo "ERROR: the encryption did not start; $root_part is still plain"; return 1; }
    local tries=0
    while cryptsetup luksDump "$root_part" | grep -q online-reencrypt; do
        tries=$((tries + 1))
        [ "$tries" -le 5 ] || { echo "ERROR: still reencrypting after 5 resumes"; return 1; }
        cryptsetup reencrypt --resume-only "${key[@]}" "$root_part"
    done
    tries=0
    until cryptsetup luksOpen "${key[@]}" "$root_part" rootfs; do
        tries=$((tries + 1))
        [ "$tries" -lt 3 ] || { echo "ERROR: could not open $root_part; the encryption is complete: open it by hand, e2fsck and resize2fs /dev/mapper/rootfs"; return 1; }
    done
    e2fsck -fy /dev/mapper/rootfs
    resize2fs /dev/mapper/rootfs
    uuid=$(cryptsetup luksUUID "$root_part")
    finish_cmdline "$boot/cmdline.txt" "$uuid"
    echo "Encrypted. cmdline.txt names the LUKS root ($uuid); the next boot asks for the passphrase."
    sync
    umount "$boot" || true
    reboot -f
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    main "$@"
fi
