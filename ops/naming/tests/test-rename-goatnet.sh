#!/usr/bin/env bash
# The rename driver moves a two-site goatnet from legacy names to ADR 1293 names, and back,
# with no row lost and replication working both ways after each move.
#
#   bash ops/naming/tests/test-rename-goatnet.sh        (docker; image postgres-spock, IMAGE= to override)
#
# Site north: legacy site_id zagros-dev (node zagros_dev, zagros_dev_kratos), the hub.
# Site south: legacy site_id zagros-dev-b, a pair (node zagros_dev_b_a, zagros_dev_b_a_kratos).
# netbird replicates set netbird_mgmt (table peers); kratos replicates set ory_narrow
# (table identities, whose metadata_admin carries owner_site); goat_hub_site is in no set.
set -euo pipefail
cd "$(dirname "$0")"
DRIVER="$(cd .. && pwd)/rename-goatnet.py"
IMAGE="${IMAGE:-ghcr.io/usareur-af/postgres-spock:latest}"
P="rn-$$"; NET="$P-net"; PW="rename-test"
RUN="$(mktemp -d)"
cleanup() { docker rm -fv "$P-north" "$P-south" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; rm -rf "$RUN"; }
trap cleanup EXIT
q() { docker exec -i "$P-$1" psql -U postgres -d "$2" -v ON_ERROR_STOP=1 -tAXq -c "$3"; }
fail() { echo "FAIL: $*"; exit 1; }

docker network create "$NET" >/dev/null
for s in north south; do
  docker run -d --name "$P-$s" --network "$NET" -e POSTGRES_PASSWORD="$PW" "$IMAGE" \
    postgres -c config_file=/etc/postgresql/postgresql.conf >/dev/null
done
for s in north south; do
  for _ in $(seq 90); do docker exec "$P-$s" pg_isready -h 127.0.0.1 -U postgres >/dev/null 2>&1 && break; sleep 2; done
  q $s postgres "CREATE ROLE replicator LOGIN SUPERUSER PASSWORD '$PW'"
  docker exec -u root "$P-$s" bash -c "echo 'host all replicator 0.0.0.0/0 scram-sha-256' >> /etc/postgresql/pg_hba.conf"
  q $s postgres "SELECT pg_reload_conf()" >/dev/null
  for db in netbird kratos; do
    [ -n "$(q $s postgres "SELECT 1 FROM pg_database WHERE datname='$db'")" ] || q $s postgres "CREATE DATABASE $db"
    q $s $db "CREATE EXTENSION IF NOT EXISTS spock" 2>/dev/null
  done
  q $s netbird "CREATE TABLE peers(id text PRIMARY KEY, v text)"
  q $s kratos "CREATE TABLE identities(id text PRIMARY KEY, metadata_admin jsonb)"
  q $s kratos "CREATE TABLE goat_hub_site(site text NOT NULL)"
  q $s kratos "INSERT INTO goat_hub_site VALUES ('zagros_dev')"
done

declare -A NODE=([north/netbird]=zagros_dev [north/kratos]=zagros_dev_kratos [south/netbird]=zagros_dev_b_a [south/kratos]=zagros_dev_b_a_kratos)
declare -A SET=([netbird]=netbird_mgmt [kratos]=ory_narrow)
declare -A TABLE=([netbird]=peers [kratos]=identities)
for s in north south; do for db in netbird kratos; do
  q $s $db "SELECT spock.node_create(node_name := '${NODE[$s/$db]}', dsn := 'host=$P-$s port=5432 dbname=$db user=replicator password=$PW')" >/dev/null
  q $s $db "SELECT spock.repset_create('${SET[$db]}')" >/dev/null
  q $s $db "SELECT spock.repset_add_table('${SET[$db]}', '${TABLE[$db]}'::regclass, false)" >/dev/null
done; done
legacy_sub() { # <provider site> <subscriber site> <db>
  local p="${NODE[$1/$3]}" s="${NODE[$2/$3]}"
  if [ "$3" = kratos ]; then echo "ory_sub_${p}_to_${s}"; else echo "sub_${p}_to_${s}"; fi
}
for db in netbird kratos; do
  for pair in "north south" "south north"; do set -- $pair
    q $2 $db "SELECT spock.sub_create(subscription_name := '$(legacy_sub $1 $2 $db)', provider_dsn := 'host=$P-$1 port=5432 dbname=$db user=replicator password=$PW', replication_sets := ARRAY['${SET[$db]}'], synchronize_data := false, forward_origins := ARRAY[]::text[])" >/dev/null
  done
done

wait_rows() { # <site> <db> <sql> <want>
  for _ in $(seq 60); do [ "$(q $1 $2 "$3")" = "$4" ] && return 0; sleep 1; done
  fail "$1/$2: '$3' gave '$(q $1 $2 "$3")', want '$4'"
}
round() { # <tag>: a row written at each site reaches the other, in both databases
  q north netbird "INSERT INTO peers VALUES ('n-$1','x')"; q south netbird "INSERT INTO peers VALUES ('s-$1','x')"
  q north kratos "INSERT INTO identities VALUES ('n-$1', '{\"owner_site\":\"$2\"}')"
  q south kratos "INSERT INTO identities VALUES ('s-$1', '{\"owner_site\":\"$3\"}')"
  wait_rows south netbird "SELECT count(*) FROM peers WHERE id='n-$1'" 1
  wait_rows north netbird "SELECT count(*) FROM peers WHERE id='s-$1'" 1
  wait_rows south kratos "SELECT count(*) FROM identities WHERE id='n-$1'" 1
  wait_rows north kratos "SELECT count(*) FROM identities WHERE id='s-$1'" 1
}
sleep 5
round before zagros_dev zagros_dev_b_a
echo "ok: legacy wiring replicates"

cat > "$RUN/plan.yaml" <<EOF
goatnet: zagros-dev
databases: [netbird, kratos]
hub: {old: zagros_dev, new: north}
sites:
  - name: north
    old: {netbird: zagros_dev, kratos: zagros_dev_kratos}
    psql: "docker exec -i $P-north psql -U postgres -v ON_ERROR_STOP=1 -tAXq"
  - name: south
    old: {netbird: zagros_dev_b_a, kratos: zagros_dev_b_a_kratos}
    psql: "docker exec -i $P-south psql -U postgres -v ON_ERROR_STOP=1 -tAXq"
restamp:
  - {db: kratos, sql: "UPDATE identities SET metadata_admin = jsonb_set(metadata_admin, '{owner_site}', to_jsonb(:'new'::text)) WHERE metadata_admin->>'owner_site' = :'old'"}
EOF

python3 "$DRIVER" --plan "$RUN/plan.yaml" --run-dir "$RUN/plan" >/dev/null || fail "the plan (no --apply) failed"
[ "$(q north netbird "SELECT node_name FROM spock.node n JOIN spock.local_node l USING (node_id)")" = zagros_dev ] || fail "a plan run changed a node"

python3 "$DRIVER" --plan "$RUN/plan.yaml" --run-dir "$RUN/fwd" --apply || { cat "$RUN/fwd/progress.log"; fail "forward run"; }
for s in north south; do for db in netbird kratos; do
  got="$(q $s $db "SELECT node_name FROM spock.node n JOIN spock.local_node l USING (node_id)")"
  [ "$got" = "$s" ] || fail "$s/$db node is $got"
done; done
[ "$(q north netbird "SELECT string_agg(sub_name, ',') FROM spock.subscription")" = sub_south_to_north ] || fail "north netbird subscription"
[ "$(q south kratos "SELECT string_agg(sub_name, ',') FROM spock.subscription")" = sub_north_to_south ] || fail "south kratos subscription"
for s in north south; do
  [ "$(q $s kratos "SELECT site FROM goat_hub_site")" = north ] || fail "$s hub not restamped"
  [ "$(q $s kratos "SELECT count(*) FROM identities WHERE metadata_admin->>'owner_site' IN ('zagros_dev','zagros_dev_b_a')")" = 0 ] || fail "$s owner_site not restamped"
  [ "$(q $s netbird "SELECT count(*) FROM peers")" = 2 ] || fail "$s lost a row"
done
round after north south
echo "ok: forward run renamed nodes and subscriptions, restamped, and replicates"

python3 "$DRIVER" --plan "$RUN/plan.yaml" --run-dir "$RUN/fwd" --apply >/dev/null || fail "a second forward run is not idempotent"
round again north south
echo "ok: a second forward run changes nothing"

python3 "$DRIVER" --plan "$RUN/plan.yaml" --run-dir "$RUN/back" --rollback 7 --apply || { cat "$RUN/back/progress.log"; fail "rollback"; }
[ "$(q south netbird "SELECT node_name FROM spock.node n JOIN spock.local_node l USING (node_id)")" = zagros_dev_b_a ] || fail "rollback node"
[ "$(q north kratos "SELECT string_agg(sub_name, ',') FROM spock.subscription")" = "ory_sub_zagros_dev_b_a_kratos_to_zagros_dev_kratos" ] || fail "rollback subscription name: $(q north kratos "SELECT string_agg(sub_name, ',') FROM spock.subscription")"
[ "$(q north kratos "SELECT site FROM goat_hub_site")" = zagros_dev ] || fail "rollback hub"
sleep 5
round back zagros_dev zagros_dev_b_a
[ "$(q north netbird "SELECT count(*) FROM peers")" = 8 ] || fail "row count after rollback: $(q north netbird "SELECT count(*) FROM peers")"
echo "ok: rollback restores the legacy names and replicates"

python3 "$DRIVER" --plan "$RUN/plan.yaml" --run-dir "$RUN/clean" --from 10 --to 10 --apply >/dev/null || fail "clean up"
[ -z "$(q north kratos "SELECT 1 FROM pg_namespace WHERE nspname='goat_rename'")" ] || fail "goat_rename left behind"
echo "PASS: test-rename-goatnet"
