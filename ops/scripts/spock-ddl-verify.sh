#!/usr/bin/env bash
# spock-ddl-verify.sh — on one site host, prove that only the replicator calls
# Spock's functions, and only the routines spock-mesh-peering grants it
# (docs/design/spock-mesh-peering.md, "Who may call Spock's functions").
#
# usage (on the host, as root): spock-ddl-verify.sh [<postgres container>]
#   from a deploy tree: ansible <hosts> -b -m script -a ops/scripts/spock-ddl-verify.sh
#
# For every database that carries the spock extension:
#   - PUBLIC holds EXECUTE on no routine in schema spock
#   - the replicator holds EXECUTE on no routine outside
#     spock_mesh_replicator_routines (listed below; the same list as the role's
#     defaults, kept equal by tests/test_spock_public_execute.py), and on no
#     replicate_ddl overload
#   - where Spock is wired (spock.local_node has a row), the replicator holds
#     EXECUTE on every routine in that list
#   - the replicator is no superuser
#   - the monitoring login, where it exists, executes no spock routine and reads
#     no spock table but the five the exporter reads (spock-monitoring-grants.sh)
# A host with no such container, or a streaming standby, has nothing to check
# and passes. Exit 0 only when every check holds.
set -euo pipefail

C="${1:-postgres-a}"
ROLE="${SPOCK_REPLICATOR_ROLE:-replicator}"
MON="${PG_MONITORING_ROLE:-monitoring}"
MON_TABLES="'subscription', 'local_node', 'local_sync_status', 'resolutions', 'exception_log'"
ROUTINES="spock.node_info()
spock.repset_show_table(regclass, text[])
spock.table_data_filtered(anyelement, regclass, text[])
spock.pause_apply_workers()
spock.resume_apply_workers()"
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

bad=0; seen=0
super="$(q postgres "SELECT coalesce((SELECT rolsuper::text FROM pg_roles WHERE rolname = '$ROLE'), 'absent')")"
echo "$H: $ROLE superuser: $super"
[ "$super" = true ] && bad=1
want="$(printf '%s\n' "$ROUTINES" | sed "s/'/''/g" | sed "s/.*/'&'::regprocedure/" | paste -sd, -)"
for db in $(q postgres "SELECT datname FROM pg_database WHERE datallowconn AND NOT datistemplate ORDER BY 1"); do
  [ "$(q "$db" "SELECT count(*) FROM pg_extension WHERE extname = 'spock'")" = 1 ] || continue
  seen=$((seen + 1))
  row="$(q "$db" "WITH f AS (SELECT p.oid, p.proname FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = 'spock')
    SELECT
      (SELECT count(*) FROM f WHERE has_function_privilege('public', f.oid, 'EXECUTE')),
      (SELECT count(*) FROM f WHERE has_function_privilege('$ROLE', f.oid, 'EXECUTE')
                                AND f.oid NOT IN ($want)),
      (SELECT count(*) FROM unnest(ARRAY[$want]::oid[]) w WHERE NOT has_function_privilege('$ROLE', w, 'EXECUTE')),
      (SELECT count(*) FROM f WHERE f.proname = 'replicate_ddl' AND has_function_privilege('$ROLE', f.oid, 'EXECUTE'))" | tr '|' ' ')"
  read -r pub extra missing ddl <<<"$row"
  [ "$(q "$db" "SELECT count(*) FROM spock.local_node")" != 0 ] || missing=0
  echo "$H $db: PUBLIC executes $pub; $ROLE executes $extra beyond its list, lacks $missing of it, executes $ddl replicate_ddl"
  [ "$pub" = 0 ] && [ "$extra" = 0 ] && [ "$missing" = 0 ] && [ "$ddl" = 0 ] || bad=1
  if [ "$(q "$db" "SELECT count(*) FROM pg_roles WHERE rolname = '$MON'")" = 1 ]; then
    mon="$(q "$db" "SELECT
        (SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = 'spock' AND c.relkind IN ('r', 'v', 'p') AND c.relname NOT IN ($MON_TABLES)
           AND has_table_privilege('$MON', c.oid, 'SELECT')),
        (SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
         WHERE n.nspname = 'spock' AND has_function_privilege('$MON', p.oid, 'EXECUTE'))" | tr '|' ' ')"
    read -r mread mexec <<<"$mon"
    echo "$H $db: $MON reads $mread spock tables beyond the exporter's, executes $mexec spock routines"
    [ "$mread" = 0 ] && [ "$mexec" = 0 ] || bad=1
  fi
done
[ "$seen" -gt 0 ] || echo "$H: no database carries spock, nothing to check"
exit "$bad"
