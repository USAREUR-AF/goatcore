# shellcheck shell=bash
# goat-known-hosts.sh: the SSH options that check a goatnet machine's host key
# against the goatnet's own known_hosts, as every play does (ops/ansible/ansible.cfg).
#
#   . ops/scripts/lib/goat-known-hosts.sh
#   ssh "${GOAT_HOSTKEY_OPTS[@]}" user@host ...
#
# Each goatnet has one known_hosts, tracked in its overlay at
# <overlay>/inventory/<goatnet>/known_hosts; GOAT_KNOWN_HOSTS names it by its
# absolute path. Sourcing this file ends the script (GB-457) when it is unset,
# relative, not a goatnet's known_hosts, or another goatnet's than GOAT_GOATNET
# names (ops/scripts/lib/goat_known_hosts.py holds the same rule). A lab of
# throwaway machines (GOAT_LAB_SSH=1) may name any absolute file, or leave it
# unset and use ops/ansible/inventory/known_hosts in this tree. ops/scripts/goatnet-known-hosts.py
# records keys in it. A machine whose key is not recorded, or differs, is refused
# by ssh. A tunnel hop that only carries the TCP connection (a door's
# ProxyCommand) is not a machine of the goatnet and keeps its own options; the
# machine at its far end is checked here.
goat_known_hosts_check() {
  local v="${GOAT_KNOWN_HOSTS:-}" name
  if [ -z "$v" ]; then
    if [ "${GOAT_LAB_SSH:-}" = 1 ]; then
      GOAT_KNOWN_HOSTS="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/ansible/inventory/known_hosts"
      return 0
    fi
    echo "GB-457: GOAT_KNOWN_HOSTS is not set. Export the absolute path of this goatnet's known_hosts, <overlay>/inventory/<goatnet>/known_hosts (the overlay's .envrc does this)." >&2
    return 1
  fi
  # The file as it resolves: a link to another goatnet's file is that file.
  case "$v" in
    /*) v="$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$v")" ;;
  esac
  # A lab's throwaway machines: any absolute file but a goatnet's own, which is
  # checked as on any run.
  case "$v" in
    /*/inventory/*/known_hosts) ;;
    /*) [ "${GOAT_LAB_SSH:-}" = 1 ] && return 0 ;;
  esac
  name="${v%/known_hosts}"; name="${name##*/}"
  case "$v" in
    *[[:space:]]*) echo "GB-457: GOAT_KNOWN_HOSTS is '$v', which holds a space; name a path without one, <overlay>/inventory/<goatnet>/known_hosts." >&2; return 1 ;;
  esac
  case "$name" in
    ""|[!A-Za-z0-9]*|*[!A-Za-z0-9_.-]*) name="" ;;
  esac
  # Exactly <name>/known_hosts after the last inventory/: no deeper path.
  case "${v##*/inventory/}" in */*/*) name="" ;; esac
  case "$v" in
    /?*/inventory/*/known_hosts) [ -n "$name" ] || { echo "GB-457: GOAT_KNOWN_HOSTS is $v, which is not a goatnet's known_hosts (<overlay>/inventory/<goatnet>/known_hosts)." >&2; return 1; } ;;
    /*) echo "GB-457: GOAT_KNOWN_HOSTS is $v, which is not a goatnet's known_hosts (<overlay>/inventory/<goatnet>/known_hosts)." >&2; return 1 ;;
    *) echo "GB-457: GOAT_KNOWN_HOSTS is '$v', a relative path. Export it as an absolute path, <overlay>/inventory/<goatnet>/known_hosts." >&2; return 1 ;;
  esac
  if [ -z "${GOAT_GOATNET:-}" ]; then
    echo "GB-457: this run's goatnet is not known, so GOAT_KNOWN_HOSTS ($v) cannot be checked against it. Name the goatnet: GOAT_GOATNET=<goatnet> (the overlay's .envrc does this; a goatbuilder verb sets it from its environment)." >&2
    return 1
  fi
  if [ "$name" != "$GOAT_GOATNET" ]; then
    echo "GB-457: GOAT_KNOWN_HOSTS is goatnet $name's known_hosts, and this run is for $GOAT_GOATNET. Export $GOAT_GOATNET's: <overlay>/inventory/$GOAT_GOATNET/known_hosts." >&2
    return 1
  fi
}
goat_known_hosts_check || exit 1
# shellcheck disable=SC2034  # read by the scripts that source this file
GOAT_HOSTKEY_OPTS=(-o StrictHostKeyChecking=yes -o "UserKnownHostsFile=$GOAT_KNOWN_HOSTS" -o GlobalKnownHostsFile=/dev/null -o KnownHostsCommand=none -o VerifyHostKeyDNS=no -o UpdateHostKeys=no)
# The same options as one shell-quoted string, for a script that builds its ssh
# command as a string and runs it through eval.
# shellcheck disable=SC2034
GOAT_HOSTKEY_STR="$(printf '%q ' "${GOAT_HOSTKEY_OPTS[@]}")"
