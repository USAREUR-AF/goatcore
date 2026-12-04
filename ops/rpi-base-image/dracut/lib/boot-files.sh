# shellcheck shell=sh
# ops/rpi-base-image/dracut/lib/boot-files.sh: the boot files a Raspberry Pi's
# firmware reads, for the Ubuntu 26.04 steps that change them. Sourced, not
# run; POSIX sh (no local: its variables are named _bf_*).
#
# The os_prefix config.txt gives the firmware for one section: "all" (lines
# under [all] or before any section) or "tryboot" (lines under [tryboot]).
# The firmware reads <prefix>initrd.img and <prefix>cmdline.txt. On 26.04 the
# Pi 5's flash-kernel is piboot-try's pi-try method: it moves the boot files
# under current/, sets os_prefix=current/ for [all] and new/ for [tryboot],
# writes each rebuilt initramfs to new/initrd.img and copies
# current/cmdline.txt to new/cmdline.txt; the top-level copies the move leaves
# are stale. Without os_prefix the firmware reads the top-level files.
boot_prefix() {
    awk -v want="$2" '
        /^[[:space:]]*#/ { next }
        /^[[:space:]]*\[/ { sec = $0; gsub(/[][[:space:]]/, "", sec); next }
        /^[[:space:]]*os_prefix=/ {
            v = $0; sub(/^[[:space:]]*os_prefix=/, "", v); gsub(/[[:space:]]/, "", v)
            if ((want == "all" && (sec == "" || sec == "all")) || (want == "tryboot" && sec == "tryboot")) p = v
        }
        END { print p }' "$1/config.txt" 2>/dev/null
}

# The initramfs the next boot loads: the [tryboot] prefix's (flash-kernel has
# just written it, and the next boot tries it), else the [all] prefix's, else
# the top-level one.
boot_next_initrd() {
    _bf_p="$(boot_prefix "$1" tryboot)"
    [ -n "$_bf_p" ] || _bf_p="$(boot_prefix "$1" all)"
    printf '%s\n' "$1/${_bf_p}initrd.img"
}

# The command lines the firmware reads: the [all] and [tryboot] prefixes'
# (the next boot tries one and falls back to the other), or the top-level one
# when config.txt sets no os_prefix.
boot_cmdline_files() {
    _bf_a="$(boot_prefix "$1" all)"
    _bf_t="$(boot_prefix "$1" tryboot)"
    if [ -z "$_bf_a$_bf_t" ]; then
        printf '%s\n' "$1/cmdline.txt"
        return 0
    fi
    [ -z "$_bf_a" ] || printf '%s\n' "$1/${_bf_a}cmdline.txt"
    [ -z "$_bf_t" ] || [ "$_bf_t" = "$_bf_a" ] || printf '%s\n' "$1/${_bf_t}cmdline.txt"
}
