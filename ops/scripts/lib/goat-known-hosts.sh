# shellcheck shell=bash
# goat-known-hosts.sh: the SSH options that check a goatnet machine's host key
# against the goatnet's own known_hosts, as every play does (ops/ansible/ansible.cfg).
#
#   . ops/scripts/lib/goat-known-hosts.sh
#   ssh "${GOAT_HOSTKEY_OPTS[@]}" user@host ...
#
# GOAT_KNOWN_HOSTS (default ops/ansible/inventory/known_hosts in this tree) names
# the file; ops/scripts/goatnet-known-hosts.py records keys in it. A machine
# whose key is not recorded, or differs, is refused by ssh. A tunnel hop that
# only carries the TCP connection (a door's ProxyCommand) is not a machine of the
# goatnet and keeps its own options; the machine at its far end is checked here.
GOAT_KNOWN_HOSTS="${GOAT_KNOWN_HOSTS:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/ansible/inventory/known_hosts}"
# shellcheck disable=SC2034  # read by the scripts that source this file
GOAT_HOSTKEY_OPTS=(-o StrictHostKeyChecking=yes -o "UserKnownHostsFile=$GOAT_KNOWN_HOSTS" -o GlobalKnownHostsFile=/dev/null)
# The same options as one shell-quoted string, for a script that builds its ssh
# command as a string and runs it through eval.
# shellcheck disable=SC2034
GOAT_HOSTKEY_STR="$(printf '%q ' "${GOAT_HOSTKEY_OPTS[@]}")"
