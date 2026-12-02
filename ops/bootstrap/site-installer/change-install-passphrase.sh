#!/usr/bin/env bash
# change-install-passphrase.sh — after the first unlock of a machine the site installer
# set up, replace its one-time install passphrase with the machine's value from the team
# store, then prove the one-time value no longer opens the disk.
#
#   change-install-passphrase.sh <ssh-target> <one-time-passphrase-file> <stored-passphrase-file>
#
# <ssh-target> is goat@<address> (key login, passwordless sudo, as installed). The two
# files hold the bare passphrases (no trailing newline needed); read them from the
# installer's state directory and from the team store, e.g. through process
# substitution, so neither is written to disk here. Each value travels over SSH on
# standard input into a 0600 file under /dev/shm (memory; the login user can write
# there, where /run is root's) and is removed at once.
set -euo pipefail
[ "$#" -eq 3 ] || { echo "usage: $0 <ssh-target> <one-time-passphrase-file> <stored-passphrase-file>" >&2; exit 2; }
target="$1"; old="$2"; new="$3"
# CIP_SSH_OPTS: extra ssh options, e.g. "-i <key>".
# shellcheck disable=SC2086 # CIP_SSH_OPTS is a list of options
ssh_() { ssh -o BatchMode=yes -o ConnectTimeout=15 ${CIP_SSH_OPTS:-} "$target" "$@"; }

dev="$(ssh_ "lsblk -rpno NAME,FSTYPE | awk '\$2==\"crypto_LUKS\"{print \$1; exit}'")"
[ -n "$dev" ] || { echo "change-install-passphrase: no LUKS device on $target" >&2; exit 1; }
echo "change-install-passphrase: LUKS device $dev on $target"

# shellcheck disable=SC2016 # expanded on the remote side
remote='set -eu
umask 077
d=$(mktemp -d /dev/shm/cip.XXXXXX)
trap "rm -rf \"$d\"" EXIT
IFS= read -r old; IFS= read -r new
printf %s "$old" > "$d/old"; printf %s "$new" > "$d/new"
dev="$1"
sudo -n cryptsetup open --test-passphrase --key-file "$d/old" "$dev" || { echo "the one-time passphrase does not open $dev" >&2; exit 3; }
sudo -n cryptsetup luksChangeKey --key-file "$d/old" "$dev" "$d/new"
sudo -n cryptsetup open --test-passphrase --key-file "$d/new" "$dev" && echo "stored passphrase opens $dev: yes"
if sudo -n cryptsetup open --test-passphrase --key-file "$d/old" "$dev" 2>/dev/null; then
  echo "one-time passphrase still opens $dev" >&2; exit 4
fi
echo "one-time passphrase opens $dev: no"'
{ head -c 4096 "$old" | tr -d '\n'; echo; head -c 4096 "$new" | tr -d '\n'; echo; } \
  | ssh_ "bash -c '$remote' change-install-passphrase '$dev'"
