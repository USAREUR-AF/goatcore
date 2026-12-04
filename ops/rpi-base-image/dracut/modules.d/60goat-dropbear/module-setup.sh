#!/usr/bin/env bash
# shellcheck shell=bash
# dracut module goat-dropbear: an SSH login in the initramfs whose only command
# answers systemd-cryptsetup's passphrase prompt, so a Pi with no console can
# be unlocked over the network. ../../03b-headless-unlock.sh installs this
# directory as /usr/lib/dracut/modules.d/60goat-dropbear and writes the two
# files it reads from /etc/goat/initramfs-ssh:
#   dropbear_ed25519_host_key   the initramfs's own host key (dropbear format)
#   authorized_keys             the operator's key, with the forced command
#
# It follows the pattern of dracut-sshd (an SSH daemon unit enabled in the
# initrd, after network-online, stopped before switch-root, and
# systemd-tty-ask-password-agent to answer the prompt), with dropbear in place
# of OpenSSH: Ubuntu 26.04 packages no dracut SSH module, and dropbear-bin is
# small and runs from one host key file.
#
# dracut sources this file and calls check, depends and install; the
# variables and inst_* helpers are dracut's.

GOAT_SSH_DIR="${dracutsysrootdir-}/etc/goat/initramfs-ssh"

# Only when asked for (add_dracutmodules), and only when everything it carries
# is on the machine: dracut stops with an error for a module that was asked
# for and cannot be installed, rather than building an image without it.
check() {
    require_binaries /usr/sbin/dropbear systemd-tty-ask-password-agent || return 1
    [ -s "$GOAT_SSH_DIR/dropbear_ed25519_host_key" ] || return 1
    [ -s "$GOAT_SSH_DIR/authorized_keys" ] || return 1
    return 255
}

depends() {
    echo network systemd
    return 0
}

install() {
    inst_binary /usr/sbin/dropbear
    inst_multiple systemd-tty-ask-password-agent sleep

    inst_simple "$GOAT_SSH_DIR/dropbear_ed25519_host_key" /etc/dropbear/goat_ed25519_host_key
    chmod 0600 "${initdir:?}/etc/dropbear/goat_ed25519_host_key"

    inst_dir /root/.ssh
    chmod 0700 "${initdir:?}/root" "${initdir:?}/root/.ssh"
    inst_simple "$GOAT_SSH_DIR/authorized_keys" /root/.ssh/authorized_keys
    chmod 0600 "${initdir:?}/root/.ssh/authorized_keys"

    # dropbear runs the forced command through root's login shell and accepts
    # only a shell /etc/shells lists. The initramfs has /bin/sh, not always
    # the host's root shell: root logs in to /bin/sh with home /root.
    local pw="${initdir:?}/etc/passwd" sh="${initdir:?}/etc/shells"
    mkdir -p "${initdir:?}/etc"
    : > "$pw.goat"
    [ ! -f "$pw" ] || grep -v '^root:' "$pw" > "$pw.goat" || true
    { echo 'root:x:0:0:root:/root:/bin/sh'; cat "$pw.goat"; } > "$pw"
    rm -f "$pw.goat"
    grep -qx /bin/sh "$sh" 2>/dev/null || echo /bin/sh >> "$sh"

    inst_script "${moddir:?}/goat-unlock.sh" /usr/bin/goat-unlock
    inst_simple "${moddir:?}/goat-dropbear.service" "${systemdsystemunitdir:?}/goat-dropbear.service"
    "${SYSTEMCTL:?}" -q --root "${initdir:?}" enable goat-dropbear.service
}
