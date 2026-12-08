#!/usr/bin/env bash
# spock-dsn-verify.sh — on one site host, prove that the replicator signs in to
# its peers from the password file and that no stored peer DSN carries a password
# (docs/design/spock-mesh-peering.md, "How the replicator signs in to a peer").
#
# usage (on the host, as root): spock-dsn-verify.sh [<postgres container>]
#   from a deploy tree: ansible <hosts> -b -m script -a ops/scripts/spock-dsn-verify.sh
#
# For every database where Spock is wired (spock.node_interface has rows):
#   - no node_interface DSN contains password=
#   - every enabled subscription reports replicating
# and, when any database is wired, the password file is readable inside the
# container as postgres. A host with no such container, or a streaming standby,
# has nothing to check and passes. Exit 0 only when every check holds.
set -euo pipefail

C="${1:-postgres-a}"
PASSFILE="${SPOCK_PASSFILE:-/etc/goat/spock/replicator.pgpass}"
H="$(hostname)"

if ! docker inspect "$C" >/dev/null 2>&1; then
  echo "$H: no $C container, nothing to check"; exit 0
fi
q() { # q <db> <sql>
  docker exec -u postgres \
    -e 'PGOPTIONS=-c search_path=pg_catalog,pg_temp -c restrict_nonsystem_relation_kind=view,foreign-table -c standard_conforming_strings=on -c role=none' \
    "$C" psql -X -U postgres -d "$1" -v ON_ERROR_STOP=1 -tAq -c "$2"
}
if [ "$(q postgres "SELECT pg_is_in_recovery()")" = t ]; then
  echo "$H: $C is a streaming standby, nothing to check"; exit 0
fi

bad=0; wired=0
for db in $(q postgres "SELECT datname FROM pg_database WHERE datallowconn AND NOT datistemplate ORDER BY 1"); do
  [ "$(q "$db" "SELECT count(*) FROM pg_extension WHERE extname = 'spock'")" = 1 ] || continue
  [ "$(q "$db" "SELECT count(*) FROM spock.node_interface")" != 0 ] || continue
  wired=$((wired + 1))
  pw="$(q "$db" "SELECT count(*) FROM spock.node_interface WHERE if_dsn ~ '(^| )password='")"
  down="$(q "$db" "SELECT count(*) FROM spock.sub_show_status() s
                   JOIN spock.subscription u ON u.sub_name = s.subscription_name
                   WHERE u.sub_enabled AND s.status <> 'replicating'")"
  echo "$H $db: DSNs with a password: $pw; enabled subscriptions not replicating: $down"
  [ "$pw" = 0 ] && [ "$down" = 0 ] || bad=1
done

if [ "$wired" -gt 0 ]; then
  if docker exec -u postgres "$C" test -r "$PASSFILE"; then
    echo "$H: $PASSFILE readable in $C"
  else
    echo "$H: $PASSFILE is not readable in $C"; bad=1
  fi
else
  echo "$H: no database with Spock wired, nothing to check"
fi
exit "$bad"
