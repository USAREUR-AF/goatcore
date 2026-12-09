#!/usr/bin/env bash
# spock-dsn-verify.sh — on one site host, prove that the replicator signs in to
# its peers from the password file and that no stored peer DSN carries a password
# (docs/design/spock-mesh-peering.md, "How the replicator signs in to a peer").
#
# usage (on the host, as root): spock-dsn-verify.sh [--tls] [<postgres container>]
#   from a deploy tree: ansible <hosts> -b -m script -a "ops/scripts/spock-dsn-verify.sh --tls"
#
# For every database where Spock is wired (spock.node_interface has rows):
#   - no node_interface DSN contains password=
#   - every enabled subscription reports replicating
# and, when any database is wired, the password file is readable inside the
# container as postgres. A host with no such container, or a streaming standby,
# has nothing to check and passes. Exit 0 only when every check holds.
#
# With --tls (spock_dsn_tls on), also:
#   - every node_interface DSN (subscriptions dial these) has sslmode=verify-full and
#     sslrootcert=, and either channel_binding=require (the cross-site SCRAM
#     form) or sslcert= (the same-site certificate form)
#   - every replicator session on the server over TCP is on TLS (pg_stat_ssl)
#   - spock-mesh-peering's spock-replicator block is live: the server's
#     pg_hba_file_rules hold a hostssl rule for the replicator ahead of the
#     first 0.0.0.0/0 replicator rule, pg_ident_file_mappings map a CN to the
#     replicator in map spiffe, and neither file has a line in error
#   - each streaming standby (every physical replication session, and each
#     address in SPOCK_STANDBY_ADDRS) has a live hostssl ... cert map=spiffe
#     replication rule for its /32 in the server's pg_hba_file_rules, ahead of
#     the first 0.0.0.0/0 replication rule
# A held peer (spock_mesh_held_groups) keeps its present DSNs and sign-in:
#   SPOCK_HELD_NODES   space-separated Spock node names whose node_interface
#                      rows the TLS DSN check skips
#   SPOCK_HELD_ADDRS   space-separated client addresses whose replicator
#                      sessions the TLS session check skips
#   SPOCK_STANDBY_ADDRS  space-separated streaming standby addresses checked
#                      even when the standby is not connected
set -euo pipefail

TLS=0
if [ "${1:-}" = --tls ]; then TLS=1; shift; fi
C="${1:-postgres-a}"
# SQL array literals of the held names and addresses; each must be a plain
# identifier or address, so nothing in them is quoted.
sql_list() {
  local out="" x
  for x in $1; do
    case "$x" in *[!A-Za-z0-9_.:-]*) echo "spock-dsn-verify: '$x' is not a node name or address" >&2; exit 2 ;; esac
    out="$out${out:+,}'$x'"
  done
  printf 'ARRAY[%s]::text[]' "$out"
}
HELD_NODES="$(sql_list "${SPOCK_HELD_NODES:-}")"
HELD_ADDRS="$(sql_list "${SPOCK_HELD_ADDRS:-}")"
STANDBY_ADDRS="$(sql_list "${SPOCK_STANDBY_ADDRS:-}")"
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
  if [ "$TLS" = 1 ]; then
    plain="$(q "$db" "SELECT count(*) FROM (SELECT i.if_dsn AS d FROM spock.node_interface i
                        JOIN spock.node n ON n.node_id = i.if_nodeid
                        WHERE n.node_name::text <> ALL ($HELD_NODES)) x
                      WHERE NOT (d ~ '(^| )sslmode=''?verify-full''?( |$)' AND d ~ '(^| )sslrootcert='
                                 AND (d ~ '(^| )channel_binding=''?require''?( |$)' OR d ~ '(^| )sslcert='))")"
    echo "$H $db: DSNs without verify-full, a bundle and channel binding or a client certificate: $plain"
    [ "$plain" = 0 ] || bad=1
  fi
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

if [ "$TLS" = 1 ]; then
  notls="$(q postgres "SELECT count(*) FROM pg_stat_activity a JOIN pg_stat_ssl s USING (pid)
                       WHERE a.usename = 'replicator' AND a.client_addr IS NOT NULL AND NOT s.ssl
                         AND host(a.client_addr) <> ALL ($HELD_ADDRS)")"
  block="$(q postgres "SELECT (SELECT count(*) FROM pg_hba_file_rules r
                                WHERE r.error IS NULL AND r.type = 'hostssl' AND 'replicator' = ANY (r.user_name)
                                  AND r.line_number < COALESCE((SELECT min(w.line_number) FROM pg_hba_file_rules w
                                                                WHERE w.error IS NULL AND w.user_name && ARRAY['replicator', 'all']
                                                                  AND ((w.address = '0.0.0.0' AND w.netmask = '0.0.0.0') OR (w.address = '::' AND w.netmask = '::') OR w.address IN ('all', 'samenet'))), 2147483647))
                           || ' ' || (SELECT count(*) FROM pg_ident_file_mappings
                                      WHERE error IS NULL AND map_name = 'spiffe' AND pg_username = 'replicator')")"
  errs="$(q postgres "SELECT (SELECT count(*) FROM pg_hba_file_rules WHERE error IS NOT NULL)
                           + (SELECT count(*) FROM pg_ident_file_mappings WHERE error IS NOT NULL)")"
  echo "$H: replicator TCP sessions without TLS: $notls; replicator hostssl rules ahead of the wide line, spiffe maps: $block; lines in error: $errs"
  [ "$notls" = 0 ] && [ "$errs" = 0 ] && [ "${block%% *}" -gt 0 ] && [ "${block##* }" -gt 0 ] || bad=1
  # A physical walsender connects to no database; logical ones (Spock) do.
  standbys="$(q postgres "SELECT string_agg(a, ' ' ORDER BY a) FROM (
                            SELECT host(client_addr) AS a FROM pg_stat_activity
                            WHERE backend_type = 'walsender' AND datname IS NULL AND client_addr IS NOT NULL
                            UNION SELECT unnest($STANDBY_ADDRS)) s")"
  nocert="$(q postgres "SELECT string_agg(a, ' ' ORDER BY a) FROM (
                          SELECT host(client_addr) AS a FROM pg_stat_activity
                          WHERE backend_type = 'walsender' AND datname IS NULL AND client_addr IS NOT NULL
                          UNION SELECT unnest($STANDBY_ADDRS)) s
                        WHERE NOT EXISTS (
                          SELECT 1 FROM pg_hba_file_rules r
                          WHERE r.error IS NULL AND r.type = 'hostssl' AND r.auth_method = 'cert'
                            AND 'map=spiffe' = ANY (r.options)
                            AND r.database = ARRAY['replication'] AND r.user_name = ARRAY['replicator']
                            AND r.address = s.a AND r.netmask = '255.255.255.255'
                            AND r.line_number < COALESCE((SELECT min(w.line_number) FROM pg_hba_file_rules w
                                                          WHERE w.error IS NULL AND w.database @> ARRAY['replication']
                                                            AND ((w.address = '0.0.0.0' AND w.netmask = '0.0.0.0') OR (w.address = '::' AND w.netmask = '::') OR w.address IN ('all', 'samenet'))), 2147483647))")"
  echo "$H: streaming standbys: ${standbys:-none}; without a live certificate line: ${nocert:-none}"
  [ -z "$nocert" ] || bad=1
fi
exit "$bad"
