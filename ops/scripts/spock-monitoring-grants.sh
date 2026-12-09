#!/usr/bin/env bash
# spock-monitoring-grants.sh — on one site host, give the monitoring login in
# every database that carries spock exactly what the observability role gives
# it (roles/observability/tasks/main.yml, "Grant USAGE on the spock schema and
# SELECT on the tables the exporter reads"): USAGE on the schema, SELECT on the
# tables the exporter's queries read, and nothing else in schema spock. Any
# earlier grant on every spock table, and the default grant on future ones, is
# taken back. Use it to bring a running host to that state without a full
# observability converge; tests/test_spock_public_execute.py keeps the table
# list equal to the role's.
#
# usage (on the host, as root): spock-monitoring-grants.sh [<postgres container>]
#   from a deploy tree: ansible <hosts> -b -m script -a ops/scripts/spock-monitoring-grants.sh
#
# A host with no such container, no monitoring login, or a streaming standby
# has nothing to change and passes.
set -euo pipefail

C="${1:-postgres-a}"
ROLE="${PG_MONITORING_ROLE:-monitoring}"
TABLES="'subscription', 'local_node', 'local_sync_status', 'resolutions', 'exception_log'"
H="$(hostname)"

if ! docker inspect "$C" >/dev/null 2>&1; then
  echo "$H: no $C container, nothing to change"; exit 0
fi
q() { # q <db> <sql>
  docker exec -u postgres \
    -e 'PGOPTIONS=-c search_path=pg_catalog,pg_temp -c restrict_nonsystem_relation_kind=view,foreign-table -c standard_conforming_strings=on -c role=none' \
    "$C" psql -X -U postgres -d "$1" -v ON_ERROR_STOP=1 -tAq -c "$2"
}
if [ "$(q postgres "SELECT pg_is_in_recovery()")" = t ]; then
  echo "$H: $C is a streaming standby, nothing to change"; exit 0
fi
if [ "$(q postgres "SELECT count(*) FROM pg_roles WHERE rolname = '$ROLE'")" = 0 ]; then
  echo "$H: no $ROLE login, nothing to change"; exit 0
fi

for db in $(q postgres "SELECT datname FROM pg_database WHERE datallowconn AND NOT datistemplate ORDER BY 1"); do
  [ "$(q "$db" "SELECT count(*) FROM pg_namespace WHERE nspname = 'spock'")" = 1 ] || continue
  q "$db" "DO \$\$
    DECLARE t text;
    BEGIN
      EXECUTE 'ALTER DEFAULT PRIVILEGES IN SCHEMA spock REVOKE SELECT ON TABLES FROM $ROLE';
      EXECUTE 'REVOKE ALL ON ALL TABLES IN SCHEMA spock FROM $ROLE';
      EXECUTE 'REVOKE ALL ON ALL ROUTINES IN SCHEMA spock FROM $ROLE';
      EXECUTE 'GRANT USAGE ON SCHEMA spock TO $ROLE';
      FOREACH t IN ARRAY ARRAY[$TABLES] LOOP
        IF to_regclass('spock.' || t) IS NOT NULL THEN
          EXECUTE format('GRANT SELECT ON spock.%I TO $ROLE', t);
        END IF;
      END LOOP;
    END
    \$\$;"
  n="$(q "$db" "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                WHERE n.nspname = 'spock' AND c.relkind IN ('r', 'v', 'p') AND has_table_privilege('$ROLE', c.oid, 'SELECT')")"
  echo "$H $db: $ROLE reads $n spock tables"
done
