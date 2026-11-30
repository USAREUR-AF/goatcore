#!/usr/bin/env bash
set -euo pipefail

# =============================================================
# 04-bind-tang.sh
# Bind the encrypted root to a Tang server with Clevis, so the Pi
# unlocks at boot, without a person, while it is on the network
# that can reach that server. Off that network it waits for the
# recovery passphrase, which stays in its own keyslot.
#
# The server is trusted by its key thumbprint, given here: the
# binding never trusts a key on first sight. Read the thumbprint
# on the Tang server itself (`tang-show-keys`, or
# `jose jwk thp -i <signing key>`), not over the network.
#
# The keyslot Clevis adds is converted to PBKDF2 (600000
# iterations), as every other keyslot of the root is, so the
# header keeps only FIPS-approved primitives.
#
# At boot the initramfs needs the network: Clevis's initramfs
# hook runs after it is up. This step adds ip=dhcp to the kernel
# command line when it names no ip= of its own.
#
# Run AFTER the root is encrypted (encrypt-rootfs.sh) and unlocked.
#
# Usage:
#   sudo TANG_URL=http://192.0.2.10 TANG_THP=<thumbprint> bash 04-bind-tang.sh
# Environment:
#   TANG_URL       the Tang server's URL (http:// or https://)      required
#   TANG_THP       its signing key's thumbprint                     required
#   ROOT_PART      the root's LUKS2 partition (/dev/nvme0n1p2)
#   LUKS_KEY_FILE  a file holding the existing passphrase; without
#                  it Clevis asks for the passphrase
# Flags:
#   --device-only  bind the device and nothing else: no packages, no
#                  initramfs, no command line (the CI test's mode)
# =============================================================

info()  { printf '> %s\n' "$*"; }
step()  { printf '\n=== %s ===\n' "$*"; }
ok()    { printf '[ok] %s\n' "$*"; }
error() { printf '[error] %s\n' "$*" >&2; }

DEVICE_ONLY=0
case "${1:-}" in
    "") ;;
    --device-only) DEVICE_ONLY=1 ;;
    *) error "unknown argument $1 (the only flag is --device-only)"; exit 2 ;;
esac

[ "$(id -u)" -eq 0 ] || { error "Run as root (sudo bash 04-bind-tang.sh)"; exit 1; }

TANG_URL="${TANG_URL:-}"
TANG_THP="${TANG_THP:-}"
ROOT_PART="${ROOT_PART:-/dev/nvme0n1p2}"
LUKS_KEY_FILE="${LUKS_KEY_FILE:-}"

case "$TANG_URL" in
    http://?*|https://?*) ;;
    *) error "TANG_URL is the Tang server's URL (http:// or https://), got '${TANG_URL}'"; exit 2 ;;
esac
case "$TANG_URL" in
    *[!A-Za-z0-9.:/_-]*) error "TANG_URL holds a character a URL here may not: '${TANG_URL}'"; exit 2 ;;
esac
# A JWK thumbprint is base64url: SHA-1 (27 characters) or SHA-256 (43).
if ! printf '%s' "$TANG_THP" | grep -Eq '^[A-Za-z0-9_-]{27}$|^[A-Za-z0-9_-]{43}$'; then
    error "TANG_THP is the server's key thumbprint (base64url, 27 or 43 characters), read on the server; the binding never trusts a key on first sight"
    exit 2
fi
[ -b "$ROOT_PART" ] || { error "$ROOT_PART is not a block device"; exit 1; }
cryptsetup isLuks --type luks2 "$ROOT_PART" || { error "$ROOT_PART is not a LUKS2 device"; exit 1; }
if cryptsetup luksDump "$ROOT_PART" 2>/dev/null | grep -q 'online-reencrypt'; then
    error "LUKS reencryption incomplete. Resume from initramfs first."
    exit 1
fi
ok "$ROOT_PART is LUKS2, reencryption complete"

if [ "$DEVICE_ONLY" = 0 ]; then
    step "Step 1/4: Install Clevis (LUKS and initramfs)"
    apt-get update -qq
    apt-get install -y -qq clevis clevis-luks clevis-initramfs
    ok "clevis, clevis-luks and clevis-initramfs installed"
fi
for t in clevis jose; do command -v "$t" >/dev/null || { error "$t is not installed"; exit 1; }; done

step "Step 2/4: Bind the root to Tang (trusted by thumbprint)"
bound_slot() {
    # The keyslot of a Tang binding to this URL, from `clevis luks list`
    # (lines like: 1: tang '{"url":"http://192.0.2.10"}').
    clevis luks list -d "$ROOT_PART" 2>/dev/null \
        | awk -v u="\"url\":\"$TANG_URL\"" -F': ' '$2 ~ /^tang / && index($0, u) { print $1; exit }'
}
SLOT="$(bound_slot)"
if [ -n "$SLOT" ]; then
    ok "already bound to $TANG_URL in keyslot $SLOT"
else
    CFG="{\"url\":\"$TANG_URL\",\"thp\":\"$TANG_THP\"}"
    if [ -n "$LUKS_KEY_FILE" ]; then
        clevis luks bind -y -k "$LUKS_KEY_FILE" -d "$ROOT_PART" tang "$CFG"
    else
        info "Enter the EXISTING LUKS passphrase when asked:"
        clevis luks bind -y -d "$ROOT_PART" tang "$CFG"
    fi
    SLOT="$(bound_slot)"
    [ -n "$SLOT" ] || { error "clevis bound nothing to $TANG_URL"; exit 1; }
    ok "bound to $TANG_URL in keyslot $SLOT"
fi

step "Step 3/4: The Tang keyslot uses PBKDF2, as the others do"
KDF="$(cryptsetup luksDump --dump-json-metadata "$ROOT_PART" | python3 -c 'import json,sys; print(json.load(sys.stdin)["keyslots"][sys.argv[1]]["kdf"]["type"])' "$SLOT")"
if [ "$KDF" != pbkdf2 ]; then
    clevis luks pass -d "$ROOT_PART" -s "$SLOT" \
        | cryptsetup luksConvertKey "$ROOT_PART" --key-slot "$SLOT" --key-file - \
            --pbkdf pbkdf2 --pbkdf-force-iterations 600000
    KDF="$(cryptsetup luksDump --dump-json-metadata "$ROOT_PART" | python3 -c 'import json,sys; print(json.load(sys.stdin)["keyslots"][sys.argv[1]]["kdf"]["type"])' "$SLOT")"
    [ "$KDF" = pbkdf2 ] || { error "keyslot $SLOT is still $KDF"; exit 1; }
fi
ok "keyslot $SLOT is pbkdf2"
# The binding opens the device now, through the server, before anything at boot depends on it.
clevis luks pass -d "$ROOT_PART" -s "$SLOT" | cryptsetup --test-passphrase open --type luks2 "$ROOT_PART" --key-slot "$SLOT" --key-file - \
    || { error "the Tang binding does not open $ROOT_PART"; exit 1; }
ok "the Tang binding opens $ROOT_PART"

if [ "$DEVICE_ONLY" = 1 ]; then
    ok "--device-only: no initramfs or command line change"
    exit 0
fi

step "Step 4/4: The initramfs unlocks through Tang at boot"
CMDLINE="/boot/firmware/cmdline.txt"
[ -f "$CMDLINE" ] || CMDLINE="/boot/cmdline.txt"
[ -f "$CMDLINE" ] || { error "cmdline.txt not found"; exit 1; }
if ! tr ' ' '\n' < "$CMDLINE" | grep -q '^ip='; then
    sed -i '1 s/$/ ip=dhcp/' "$CMDLINE"
    ok "ip=dhcp added to $CMDLINE (the initramfs brings the network up for Clevis)"
else
    ok "$CMDLINE names its own ip="
fi
update-initramfs -u
KERNEL_VERSION="$(uname -r)"
if lsinitramfs "/boot/initrd.img-${KERNEL_VERSION}" 2>/dev/null | grep -q 'bin/clevis'; then
    ok "clevis is in the initramfs"
else
    error "clevis is not in /boot/initrd.img-${KERNEL_VERSION}"
    exit 1
fi
echo ""
ok "Done. Reboot on the network that reaches $TANG_URL: the Pi unlocks without a person."
echo "   Off that network, it waits for the recovery passphrase at the console."
