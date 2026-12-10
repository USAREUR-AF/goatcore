#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# goat-pg-hba-tls: the TLS form of a pg_hba.conf. Checks the image's own pg_hba.conf converts
# with no host rule left, and each kind of line on a small input.
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
CONV="$HERE/../../build/goat-pg-hba-tls"
fail=0
check() { if [ "$2" = "$3" ]; then echo "  ok   $1"; else printf '  FAIL %s\n    got:  %s\n    want: %s\n' "$1" "$3" "$2"; fail=1; fi; }

out="$(bash "$CONV" < "$HERE/../../conf/pg_hba.conf")"; rc=$?
check "the image's pg_hba.conf converts" 0 "$rc"
check "its first rule rejects TCP without TLS" "hostnossl all all all reject" "$(printf '%s\n' "$out" | grep -v '^#' | head -1)"
check "no host rule is left" 0 "$(printf '%s\n' "$out" | grep -c -E '^[[:space:]]*host[[:space:]]')"
n_host="$(grep -c -E '^[[:space:]]*host[[:space:]]' "$HERE/../../conf/pg_hba.conf")"
check "every host rule became hostssl with clientcert=verify-full" "$n_host" \
  "$(printf '%s\n' "$out" | grep -E '^[[:space:]]*hostssl[[:space:]]' | grep -c 'clientcert=verify-full$')"

check "host, with a trailing comment" "hostssl all a 192.0.2.0/24 scram-sha-256 clientcert=verify-full # note" \
  "$(printf 'host all a 192.0.2.0/24 scram-sha-256 # note\n' | bash "$CONV" | tail -1)"
check "hostssl with verify-ca" "hostssl all b ::1/128 cert clientcert=verify-full" \
  "$(printf 'hostssl all b ::1/128 cert clientcert=verify-ca\n' | bash "$CONV" | tail -1)"
check "local and comments unchanged" "local all all trust|# host all c all trust" \
  "$(printf 'local all all trust\n# host all c all trust\n' | bash "$CONV" | tail -2 | paste -sd'|' -)"
for t in hostnossl hostgssenc hostnogssenc include include_dir; do
  printf '%s all d all trust\n' "$t" | bash "$CONV" > /dev/null 2>&1
  check "$t refused" 65 "$?"
done
printf 'host all e 192.0.2.0/24 \\\n  scram-sha-256\n' | bash "$CONV" > /dev/null 2>&1
check "a rule continued with a trailing backslash refused" 65 "$?"
printf 'host all f 192.0.2.0/24 scram-sha-256 # a note \\\n' | bash "$CONV" > /dev/null 2>&1
check "a backslash inside a trailing comment is not a continuation" 0 "$?"
exit "$fail"
