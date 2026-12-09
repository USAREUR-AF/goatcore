#!/usr/bin/env bash
# shellcheck disable=SC2034  # PFX, NET, PW are read by ../lib/two-site.sh
# The mgmt host's postgres-exporter sees a Spock conflict in every
# replicated database, not only in the one its DSN names.
#
# Two postgres-spock sites replicate netbird and kratos both ways, as a
# goatnet's two host sites do. The test cuts kratos's replication, writes
# the same row at both sites, heals, and waits for Spock to record the
# conflict in kratos's spock.resolutions. It then runs postgres-exporter
# exactly as ops/compose/mgmt-host/docker-compose.obs.yml configures it
# (its image, its environment, and monitoring/postgres-exporter-queries.yml),
# against one site, with the replicated databases the observability role
# hands it, and requires spock_resolutions_total for kratos to count that
# conflict. That metric is what the SpockConflictLogged alert reads.
#
# It also requires spock_subscription_lag_replicating, which the
# SpockSubscriptionNotReplicating alert reads, for every replicated database:
# 1 for each subscription while both sites replicate, then 0 for kratos's once
# kratos's subscriptions are disabled (netbird's stay 1). And it requires the
# exporter to report no failed scrape (pg_exporter_last_scrape_error 0), which
# the PostgresExporterScrapeFailing alert reads.
#
# The monitoring role gets the grants the observability role gives it, and
# Spock's extension is made as goat makes it: PUBLIC holds no EXECUTE on its
# functions, and the replicator, no superuser, holds the grants
# spock-mesh-peering gives it. The test requires that replication and every
# metric work that way, and that a login other than the replicator holds no
# EXECUTE on Spock's functions and reads no spock table not granted to it.
#
# Substrate: Linux Docker only (CI). Two bidirectional Spock nodes on macOS
# Docker Desktop wedge the daemon.
#
#   IMAGE=postgres-spock:smoke ./run.sh

set -euo pipefail
cd "$(dirname "$0")"

IMAGE="${IMAGE:?set IMAGE to a postgres-spock image}"
PFX="pe"
NET="exporter-every-database-net"
PW="exporter"
MON_PW="monitoring-fixture"
REPO="$(cd ../../../../.. && pwd)"
COMPOSE="$REPO/ops/compose/mgmt-host/docker-compose.obs.yml"
QUERIES="$REPO/ops/compose/mgmt-host/monitoring/postgres-exporter-queries.yml"
# The databases this fixture replicates, as the observability role names
# them to the exporter (POSTGRES_EXPORTER_SPOCK_DATABASES).
DATABASES="netbird,kratos"
# shellcheck source=../lib/two-site.sh
source ../lib/two-site.sh

EXPORTER="$PFX-exporter"
cleanup() {
  [[ "${KEEP:-0}" == 1 ]] && { echo "KEEP=1, leaving $PFX-a $PFX-b $EXPORTER running"; return; }
  ts_down "$EXPORTER"
}
trap cleanup EXIT
cleanup

echo "== bring up two sites; the extension as goat makes it, the replicator as spock-mesh-peering grants it"
# The routines the replicator may call, read from the role's defaults so the
# test and the role cannot drift apart.
DEFAULTS="$REPO/ops/ansible/roles/spock-mesh-peering/defaults/main.yml"
ROUTINES="$(python3 -c 'import sys, yaml; print(", ".join(yaml.safe_load(open(sys.argv[1]))["spock_mesh_replicator_routines"]))' "$DEFAULTS")"
want_n="$(python3 -c 'import sys, yaml; print(len(yaml.safe_load(open(sys.argv[1]))["spock_mesh_replicator_routines"]))' "$DEFAULTS")"
ts_up
for s in a b; do
  q "$s" postgres "ALTER ROLE replicator NOSUPERUSER REPLICATION;"
  for db in netbird kratos; do
    q "$s" "$db" "CREATE EXTENSION IF NOT EXISTS spock;
      REVOKE EXECUTE ON ALL ROUTINES IN SCHEMA spock FROM PUBLIC;
      GRANT USAGE ON SCHEMA spock TO replicator;
      GRANT SELECT ON ALL TABLES IN SCHEMA spock TO replicator;
      REVOKE EXECUTE ON ALL ROUTINES IN SCHEMA spock FROM replicator;
      GRANT EXECUTE ON FUNCTION $ROUTINES TO replicator;" >/dev/null
  done
done

fail=0
echo "== the replicator holds EXECUTE on the listed routines only, and on no replicate_ddl"
for s in a b; do
  for db in netbird kratos; do
    got="$(q "$s" "$db" "SELECT count(*) FILTER (WHERE p.proname = 'replicate_ddl') || ' ' || count(*)
      FROM pg_proc p WHERE p.pronamespace = 'spock'::regnamespace AND has_function_privilege('replicator', p.oid, 'EXECUTE');")"
    if [[ "$got" == "0 $want_n" ]]; then
      echo "  ok    site $s $db: replicator executes $want_n routines, no replicate_ddl"
    else
      echo "::error::site $s $db: replicator executes '$got' (replicate_ddl count, total), want '0 $want_n'"
      fail=1
    fi
  done
done
out="$(docker exec -e PGPASSWORD="$PW" "$PFX-a" psql -h 127.0.0.1 -U replicator -d kratos -tAX -v ON_ERROR_STOP=1 \
  -c "SELECT spock.replicate_ddl('CREATE TABLE replicator_ddl_probe (i int)', ARRAY['default'], '', 'postgres');" 2>&1 || true)"
if grep -q 'permission denied for function replicate_ddl' <<<"$out"; then
  echo "  ok    the replicator is refused spock.replicate_ddl"
else
  echo "::error::the replicator was not refused spock.replicate_ddl: $out"
  fail=1
fi

echo "== one replicated table in each database"
for s in a b; do
  for db in netbird kratos; do
    q "$s" "$db" "CREATE TABLE t (id int PRIMARY KEY, v text);"
  done
done
for db in netbird kratos; do
  ts_node_create "$db"
  for s in a b; do q "$s" "$db" "SELECT spock.repset_add_table('default', 't');" >/dev/null; done
  ts_sub_create "$db" default
done
ts_wait_replicating netbird kratos
q a kratos "INSERT INTO t VALUES (1, 'first');"
for _ in $(seq 1 30); do
  [[ "$(q b kratos "SELECT count(*) FROM t;")" == 1 ]] && break
  sleep 1
done
[[ "$(q b kratos "SELECT count(*) FROM t;")" == 1 ]] || { echo "::error::the row never reached site b"; exit 1; }


echo "== a conflict in kratos: cut, write the same row at both sites, heal"
ts_cut kratos
q a kratos "UPDATE t SET v = 'site a' WHERE id = 1;"
sleep 1
q b kratos "UPDATE t SET v = 'site b' WHERE id = 1;"
ts_heal kratos
got=0
for _ in $(seq 1 60); do
  got=$(( $(q a kratos "SELECT count(*) FROM spock.resolutions;") + $(q b kratos "SELECT count(*) FROM spock.resolutions;") ))
  [[ "$got" -gt 0 ]] && break
  sleep 1
done
[[ "$got" -gt 0 ]] || { echo "::error::Spock recorded no resolution for the conflict in kratos"; exit 1; }
site=a
[[ "$(q a kratos "SELECT count(*) FROM spock.resolutions;")" -gt 0 ]] || site=b
want="$(q "$site" kratos "SELECT count(*) FROM spock.resolutions;")"
echo "  site $site: kratos spock.resolutions holds $want row(s); netbird holds $(q "$site" netbird "SELECT count(*) FROM spock.resolutions;")"

echo "== the monitoring role, with the observability role's grants"
q "$site" postgres "CREATE ROLE monitoring LOGIN PASSWORD '$MON_PW'; GRANT pg_monitor TO monitoring;"
for db in netbird kratos; do
  q "$site" postgres "GRANT CONNECT ON DATABASE $db TO monitoring;"
  q "$site" "$db" "GRANT USAGE ON SCHEMA spock TO monitoring;
    GRANT SELECT ON spock.subscription, spock.local_node, spock.local_sync_status, spock.resolutions, spock.exception_log TO monitoring;"
done
docker exec --user root "$PFX-$site" bash -c \
  "echo 'host all monitoring 0.0.0.0/0 scram-sha-256' >> /etc/postgresql/pg_hba.conf"
q "$site" postgres "SELECT pg_reload_conf();" >/dev/null

echo "== a login other than the replicator: no EXECUTE on Spock's functions, no spock table not granted to it"
q "$site" postgres "CREATE ROLE spock_usage_only LOGIN PASSWORD '$MON_PW';"
q "$site" kratos "GRANT USAGE ON SCHEMA spock TO spock_usage_only;"
as_login() { # as_login <login> <db> <sql> -> its output, or "refused: <first line of the error>"
  local out
  if out="$(docker exec -e PGPASSWORD="$MON_PW" "$PFX-$site" psql -h 127.0.0.1 -U "$1" -d "$2" -tAX -v ON_ERROR_STOP=1 -c "$3" 2>&1)"; then
    echo "$out"
  else
    echo "refused: $(echo "$out" | head -1)"
  fi
}
for login in monitoring spock_usage_only; do
  for call in "SELECT count(*) FROM spock.sub_show_status()" "SELECT spock.repair_mode(true)" \
              "SELECT spock.sub_disable('sub_a_to_b')" "SELECT spock.repset_create('x')" \
              "SELECT count(*) FROM spock.node_interface"; do
    got="$(as_login "$login" kratos "$call")"
    if [[ "$got" == refused:*"permission denied"* ]]; then
      echo "  ok    $login refused: $call"
    else
      echo "::error::$login was not refused '$call': $got"
      fail=1
    fi
  done
done
got="$(as_login monitoring kratos "SELECT count(*) FROM spock.subscription")"
[[ "$got" == 2 || "$got" == 1 ]] || { echo "::error::monitoring cannot read spock.subscription: $got"; fail=1; }
# The compose file reaches the database as postgres-a.
docker network disconnect "$NET" "$PFX-$site"
docker network connect --alias postgres-a "$NET" "$PFX-$site"

echo "== postgres-exporter as docker-compose.obs.yml runs it"
# The service's image and environment, with the .env values the
# observability role writes substituted in.
spec=()
while IFS= read -r line; do spec+=("$line"); done < <(POSTGRES_EXPORTER_PASSWORD="$MON_PW" POSTGRES_EXPORTER_SPOCK_DATABASES="$DATABASES" python3 - "$COMPOSE" <<'EOF'
import os, re, sys
import yaml
svc = yaml.safe_load(open(sys.argv[1]))["services"]["postgres-exporter"]
def expand(v):
    def one(m):
        name, rest = m.group(1), m.group(2) or ""
        if name in os.environ:
            return os.environ[name]
        if rest.startswith(":-"):
            return rest[2:]
        sys.exit(f"{name} is not set and has no default in the compose file")
    return re.sub(r"\$\{([A-Z0-9_]+)((?::[-?])[^}]*)?\}", one, str(v))
print(svc["image"])
for k, v in (svc.get("environment") or {}).items():
    print(f"{k}={expand(v)}")
EOF
)
image="${spec[0]}"
envs=()
for kv in "${spec[@]:1}"; do envs+=(-e "$kv"); done
docker run -d --name "$EXPORTER" --network "$NET" "${envs[@]}" \
  -v "$QUERIES:/etc/postgres-exporter/queries.yml:ro" "$image" >/dev/null

metrics=""
for _ in $(seq 1 30); do
  metrics="$(docker exec "$PFX-$site" bash -c "exec 3<>/dev/tcp/$EXPORTER/9187 && printf 'GET /metrics HTTP/1.0\r\nHost: x\r\n\r\n' >&3 && cat <&3" 2>/dev/null || true)"
  grep -q '^pg_up ' <<<"$metrics" && break
  sleep 1
done
grep -q '^pg_up 1' <<<"$metrics" || { echo "::error::the exporter never answered with pg_up 1"; docker logs "$EXPORTER" 2>&1 | tail -20; exit 1; }
echo "$metrics" | grep -E '^spock_resolutions_total' | sed 's/^/  /' || true

line="$(grep -E '^spock_resolutions_total\{[^}]*datname="kratos"' <<<"$metrics" || true)"
if [[ -z "$line" ]]; then
  echo "::error::no spock_resolutions_total series for kratos: the exporter does not read kratos's spock.resolutions, so SpockConflictLogged cannot see its conflicts"
  docker logs "$EXPORTER" 2>&1 | grep -i spock | tail -5
  fail=1
elif [[ "${line##* }" != "$want" ]]; then
  echo "::error::spock_resolutions_total for kratos is ${line##* }, kratos's spock.resolutions holds $want"
  fail=1
fi
grep -qE '^spock_resolutions_total\{[^}]*datname="netbird"' <<<"$metrics" || {
  echo "::error::no spock_resolutions_total series for netbird"
  fail=1
}
if grep -q '^An error has occurred while serving metrics' <<<"$metrics"; then
  echo "::error::the exporter failed to serve /metrics"
  fail=1
fi

scrape() {
  local m=""
  for _ in $(seq 1 30); do
    m="$(docker exec "$PFX-$site" bash -c "exec 3<>/dev/tcp/$EXPORTER/9187 && printf 'GET /metrics HTTP/1.0\r\nHost: x\r\n\r\n' >&3 && cat <&3" 2>/dev/null || true)"
    grep -q '^pg_up ' <<<"$m" && break
    sleep 1
  done
  printf '%s\n' "$m"
}
# replicating <metrics> <db> -> the distinct values of that database's series, or "none"
replicating() {
  local v
  v="$(grep -E "^spock_subscription_lag_replicating\{[^}]*datname=\"$2\"" <<<"$1" | awk '{print $NF}' | sort -u | tr '\n' ' ')"
  echo "${v:-none}"
}
echo "== spock_subscription_lag_replicating, every replicated database"
grep -E '^spock_subscription_lag|^pg_exporter_last_scrape_error' <<<"$metrics" | sed 's/^/  /' || true
for db in netbird kratos; do
  got="$(replicating "$metrics" "$db")"
  if [[ "$got" != "1 " ]]; then
    echo "::error::spock_subscription_lag_replicating for $db is '$got', want 1: SpockSubscriptionNotReplicating cannot see $db's subscriptions"
    fail=1
  fi
done
err="$(grep -E '^pg_exporter_last_scrape_error ' <<<"$metrics" | awk '{print $NF}')"
if [[ "$err" != 0 ]]; then
  echo "::error::pg_exporter_last_scrape_error is '${err:-none}', want 0: a query fails every scrape"
  docker logs "$EXPORTER" 2>&1 | grep -i -E 'error' | sed 's/^/  /' | tail -5
  fail=1
fi
echo "== kratos's subscriptions disabled: its series reads 0, netbird's stays 1"
ts_cut kratos
sleep 3
metrics="$(scrape)"
grep -E '^spock_subscription_lag_replicating' <<<"$metrics" | sed 's/^/  /' || true
got="$(replicating "$metrics" kratos)"
[[ "$got" == "0 " ]] || { echo "::error::with kratos disabled, its spock_subscription_lag_replicating is '$got', want 0"; fail=1; }
got="$(replicating "$metrics" netbird)"
[[ "$got" == "1 " ]] || { echo "::error::with kratos disabled, netbird's spock_subscription_lag_replicating is '$got', want 1"; fail=1; }
ts_heal kratos

[[ "$fail" == 0 ]] && echo "PASS: with PUBLIC holding no EXECUTE on Spock's functions and a replicator that is no superuser and executes only the listed routines (no replicate_ddl), replication works, the exporter counts kratos's conflict ($want), reads netbird too, reports every database's subscription status, and has no failed scrape; logins other than the replicator hold no EXECUTE on Spock's functions and read only the spock tables granted to them"
exit "$fail"
