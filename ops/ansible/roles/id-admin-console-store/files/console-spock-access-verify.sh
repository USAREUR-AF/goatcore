#!/bin/sh
# Run as root on a member host. Passes where no console runs or goat_admin has no spock.
set -eu
C=${PG_CONTAINER:-postgres-a}
docker ps --format '{{.Names}}' | grep -qx goat-id-console || { echo "no console on this host"; exit 0; }
q() { docker exec -i "$C" psql -U postgres -d goat_admin -tAX -v ON_ERROR_STOP=1 -c "$1"; }
ext=$(q "SELECT count(*) FROM pg_extension WHERE extname = 'spock'")
[ "$ext" = 1 ] || { echo "goat_admin has no spock"; exit 0; }
sel=$(q "SELECT count(*) FROM unnest(ARRAY['spock.replication_set_table','spock.local_node','spock.subscription','spock.local_sync_status']) t WHERE has_table_privilege('id_console', t, 'SELECT')")
exe=$(q "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = 'spock' AND has_function_privilege('id_console', p.oid, 'EXECUTE')")
echo "id_console spock SELECT tables=$sel (want 4), EXECUTE routines=$exe (want 0)"
[ "$sel" = 4 ] && [ "$exe" = 0 ]
