#!/usr/bin/env bash
# The replicator's connections on TLS (docs/design/spock-mesh-peering.md, "TLS
# on the replicator's connections"), on real Postgres and Spock.
#
# Two sites, each with its own CA standing in for its SPIRE bundle, wired with
# what spock-mesh-peering renders (render.py: the same templates and facts the
# unit tests in test_roles.py check): pg_hba.conf, pg_ident.conf and the DSNs.
# Site a's postgres-a sits on a "mesh" network with site b and on a "compose"
# network with its own clients (a streaming standby stand-in, c). Checks:
#   1. a subscription each way on the cross-site form (verify-full against the
#      peer site's bundle, channel_binding=require, SCRAM from the password
#      file): replicating, rows flow both ways, every replicator session on TLS
#   2. cross-site refusals: a bundle of a third CA; a server holding the peer's
#      name from a third CA; a DSN naming another server than the one dialled
#   3. same-site cert map=spiffe: the mapped CN signs in with no password (and
#      on a replication connection from the standby address); refused with no
#      client certificate, with another workload's certificate from the same
#      CA, and with the mapped CN from the other site's CA
#   4. step 4 form (hostnossl reject first, clientcert on every hostssl line
#      but the SCRAM ones): a connection without TLS is refused; the cross-site
#      subscriptions reconnect and replicate; the certificate sign-in holds
#   5. spock-dsn-verify.sh --tls passes at both sites (with the standby address
#      checked live) and fails on a stored DSN without sslmode=verify-full
#   6. spock-peer-tls-watch reports both peers verified, and 0 for a peer
#      whose bundle copy is another CA's
#   7. spock-drift-watch compares the two sites over the TLS form
#
#   IMAGE      postgres-spock image (default: the published one)
#   HARNESS_DIR  parent of the work folder (default: mktemp's)
#   KEEP=1     leave containers, networks and folder in place
#
# Needs docker, openssl, jq, python3 (jinja2, yaml) and passwordless sudo (files
# owned by the container's postgres uid). No image is built.
set -euo pipefail

IMAGE="${IMAGE:-ghcr.io/usareur-af/postgres-spock:latest}"
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../../../../.." && pwd)"
PFX="dsntls$$"
X=$(( $$ % 200 + 20 ))
MESH="$PFX-mesh"; MESH_NET="10.213.$X"
COMPOSE="$PFX-compose"; COMPOSE_NET="10.214.$X"
A_MESH="$MESH_NET.10"; B_MESH="$MESH_NET.20"; ROGUE_MESH="$MESH_NET.40"
A_COMPOSE="$COMPOSE_NET.10"; C_COMPOSE="$COMPOSE_NET.30"
A_NAME=pg.zagros-a.example.org; B_NAME=pg.zagros-b.example.org
CN=pg-replicator.zagros-a.example.org
PW='fixture-pw-only'
DB=netbird
DIR="$(mktemp -d "${HARNESS_DIR:-${TMPDIR:-/tmp}}/dsn-tls.XXXXXX")"; chmod 0755 "$DIR"
PGUID=26

fail() { echo "::error::$*"; exit 1; }
cleanup() {
  local rc=$?
  if [[ "${KEEP:-}" == 1 ]]; then echo "KEEP=1: containers $PFX-*, networks $MESH $COMPOSE, folder $DIR"; return; fi
  docker rm -fv "$PFX-a" "$PFX-b" "$PFX-c" "$PFX-rogue" >/dev/null 2>&1 || true
  docker network rm "$MESH" "$COMPOSE" >/dev/null 2>&1 || true
  sudo rm -rf "$DIR"
  exit "$rc"
}
trap cleanup EXIT

# ---------------------------------------------------------------- certificates
ca() { # ca <name>
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 30 \
    -keyout "$DIR/pki/$1.key" -out "$DIR/pki/$1.pem" -subj "/CN=$1 test CA" \
    -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign 2>/dev/null
}
leaf() { # leaf <ca> <dns name> <out stem>: certificate whose CN is its first DNS name, as SPIRE writes
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$DIR/pki/$3.key" \
    -out "$DIR/pki/$3.csr" -subj "/CN=$2" 2>/dev/null
  printf 'subjectAltName=DNS:%s\nbasicConstraints=CA:FALSE\n' "$2" >"$DIR/pki/$3.ext"
  openssl x509 -req -in "$DIR/pki/$3.csr" -CA "$DIR/pki/$1.pem" -CAkey "$DIR/pki/$1.key" \
    -set_serial "0x$(openssl rand -hex 8)" -days 30 -extfile "$DIR/pki/$3.ext" -out "$DIR/pki/$3.pem" 2>/dev/null
}
mkdir -p "$DIR/pki"
for c in ca-a ca-b ca-x; do ca "$c"; done
leaf ca-a "$A_NAME" server-a
leaf ca-b "$B_NAME" server-b
leaf ca-x "$B_NAME" server-rogue
leaf ca-a "$CN" repl-a
leaf ca-a door-admit-x.zagros-a.example.org other-a
leaf ca-b "$CN" repl-b

# ---------------------------------------------------------------- site folders
# <site>/spock is mounted at /etc/goat/spock, as on a site host, and also at
# its own path, where drift-watch on the host names it.
site_dir() { # site_dir <site> <server stem> <own ca> <peer site> <peer ca>
  local d="$DIR/$1/spock"
  mkdir -p "$d/bundles" "$d/pg" "$d/tls"
  cp "$DIR/pki/$2.pem" "$d/tls/server.pem"; cp "$DIR/pki/$2.key" "$d/tls/server.key"
  cp "$DIR/pki/$3.pem" "$d/tls/ca.pem"
  cp "$DIR/pki/$3.pem" "$d/bundles/zagros-$1.pem"
  [[ -z "$4" ]] || cp "$DIR/pki/$5.pem" "$d/bundles/zagros-$4.pem"
  printf '*:*:*:replicator:%s\n' "$PW" >"$d/replicator.pgpass"
}
site_dir a server-a ca-a b ca-b
site_dir b server-b ca-b a ca-a
site_dir rogue server-rogue ca-x "" ""
python3 "$HERE/render.py" hba "$DIR/a/spock/pg" "$B_MESH" "$C_COMPOSE" "$COMPOSE_NET.0/24" 0
python3 "$HERE/render.py" hba "$DIR/b/spock/pg" "$A_MESH" "" "$MESH_NET.250/32" 0
cp "$ROOT/ops/postgres/spock/conf/pg_hba.conf" "$DIR/rogue/spock/pg/pg_hba.conf"; : >"$DIR/rogue/spock/pg/pg_ident.conf"
mkdir -p "$DIR/c"
for f in repl-a other-a repl-b; do cp "$DIR/pki/$f.pem" "$DIR/pki/$f.key" "$DIR/c/"; done
cp "$DIR/pki/ca-a.pem" "$DIR/c/"
sudo chown -R "$PGUID" "$DIR/a" "$DIR/b" "$DIR/rogue" "$DIR/c"
sudo find "$DIR/a" "$DIR/b" "$DIR/rogue" "$DIR/c" -type f \( -name '*.key' -o -name '*.pgpass' \) -exec chmod 0600 {} +
sudo find "$DIR/a" "$DIR/b" "$DIR/rogue" "$DIR/c" -type f ! \( -name '*.key' -o -name '*.pgpass' \) -exec chmod 0644 {} +

# ---------------------------------------------------------------- containers
docker network create --subnet "$MESH_NET.0/24" "$MESH" >/dev/null
docker network create --subnet "$COMPOSE_NET.0/24" "$COMPOSE" >/dev/null
SPOCK=/etc/goat/spock
start() { # start <site> <mesh ip>
  docker run -d --name "$PFX-$1" --network "$MESH" --ip "$2" -e POSTGRES_PASSWORD="$PW" \
    -v "$DIR/$1/spock:$SPOCK:ro" -v "$DIR/$1/spock:$DIR/$1/spock:ro" "$IMAGE" \
    postgres -c config_file=/etc/postgresql/postgresql.conf -c ssl=on \
    -c ssl_cert_file=$SPOCK/tls/server.pem -c ssl_key_file=$SPOCK/tls/server.key -c ssl_ca_file=$SPOCK/tls/ca.pem \
    -c hba_file=$SPOCK/pg/pg_hba.conf -c ident_file=$SPOCK/pg/pg_ident.conf >/dev/null
}
wait_ready() {
  for _ in $(seq 1 90); do
    docker exec "$1" pg_isready -h 127.0.0.1 -p 5432 -U postgres >/dev/null 2>&1 && { sleep 1; return 0; }
    sleep 1
  done
  docker logs "$1" 2>&1 | tail -30; fail "$1 never accepted a TCP connection"
}
q() { docker exec "$PFX-$1" psql -U postgres -d "$2" -v ON_ERROR_STOP=1 -tAXq -c "$3"; }
start a "$A_MESH"; start b "$B_MESH"; start rogue "$ROGUE_MESH"
docker network connect --ip "$A_COMPOSE" "$COMPOSE" "$PFX-a"
docker run -d --name "$PFX-c" --network "$COMPOSE" --ip "$C_COMPOSE" --user "$PGUID" --entrypoint sleep \
  -v "$DIR/c:/certs:ro" "$IMAGE" infinity >/dev/null
for s in a b rogue; do wait_ready "$PFX-$s"; done
for s in a b; do
  [[ "$(q "$s" postgres "SELECT count(*) FROM pg_hba_file_rules WHERE error IS NOT NULL;")" == 0 ]] \
    || fail "$s: pg_hba.conf has a line in error: $(q "$s" postgres 'SELECT line_number, error FROM pg_hba_file_rules WHERE error IS NOT NULL;')"
  q "$s" postgres "CREATE ROLE replicator WITH LOGIN REPLICATION SUPERUSER PASSWORD '$PW';"
  [[ -n "$(q "$s" postgres "SELECT 1 FROM pg_database WHERE datname = '$DB';")" ]] || q "$s" postgres "CREATE DATABASE $DB;"
  q "$s" "$DB" "CREATE EXTENSION IF NOT EXISTS spock; CREATE TABLE public.t (id int PRIMARY KEY);"
done
q rogue postgres "CREATE ROLE replicator WITH LOGIN REPLICATION SUPERUSER PASSWORD '$PW';"
[[ -n "$(q rogue postgres "SELECT 1 FROM pg_database WHERE datname = '$DB';")" ]] || q rogue postgres "CREATE DATABASE $DB;"

DSN_A="$(python3 "$HERE/render.py" dsn zagros-a "$A_NAME" "$A_MESH" "$DB")"
DSN_B="$(python3 "$HERE/render.py" dsn zagros-b "$B_NAME" "$B_MESH" "$DB")"
echo "  DSN of b: $DSN_B"

echo "== 1. cross-site subscriptions on the TLS form =="
q a "$DB" "SELECT spock.node_create('zagros_a', '$DSN_A');" >/dev/null
q b "$DB" "SELECT spock.node_create('zagros_b', '$DSN_B');" >/dev/null
for s in a b; do q "$s" "$DB" "SELECT spock.repset_add_table('default', 'public.t');" >/dev/null; done
q a "$DB" "SELECT spock.sub_create(subscription_name := 'sub_zagros_b_zagros_a', provider_dsn := '$DSN_B', replication_sets := ARRAY['default'], synchronize_structure := false, synchronize_data := false, forward_origins := ARRAY[]::text[]);" >/dev/null
q b "$DB" "SELECT spock.sub_create(subscription_name := 'sub_zagros_a_zagros_b', provider_dsn := '$DSN_A', replication_sets := ARRAY['default'], synchronize_structure := false, synchronize_data := false, forward_origins := ARRAY[]::text[]);" >/dev/null
wait_replicating() { # wait_replicating <site>
  local st=""
  for _ in $(seq 1 60); do
    st="$(q "$1" "$DB" "SELECT string_agg(status, ',') FROM spock.sub_show_status();")"
    [[ "$st" =~ ^(replicating,?)+$ ]] && return 0
    sleep 1
  done
  docker logs "$PFX-$1" 2>&1 | tail -20; fail "$1 subscriptions are '$st'"
}
expect_rows() { # expect_rows <site> <n>
  local got=""
  for _ in $(seq 1 30); do
    got="$(q "$1" "$DB" "SELECT count(*) FROM public.t;")"
    [[ "$got" == "$2" ]] && return 0
    sleep 1
  done
  fail "$1 holds $got rows, want $2"
}
wait_replicating a; wait_replicating b
q a "$DB" "INSERT INTO public.t VALUES (1);"; expect_rows b 1
q b "$DB" "INSERT INTO public.t VALUES (2);"; expect_rows a 2
for s in a b; do
  got="$(q "$s" postgres "SELECT count(*) FILTER (WHERE s.ssl AND s.version = 'TLSv1.3'), count(*) FILTER (WHERE NOT s.ssl) FROM pg_stat_activity a JOIN pg_stat_ssl s USING (pid) WHERE a.usename = 'replicator' AND a.client_addr IS NOT NULL;")"
  [[ "$got" =~ ^[1-9][0-9]*\|0$ ]] || fail "$s: replicator sessions on TLSv1.3 | without TLS = $got"
done
echo "  replicating both ways; every replicator session on TLSv1.3"

echo "== 2. cross-site refusals =="
peer_try() { # peer_try <conninfo>  -> psql from site a's container, output in $out
  out="$(docker exec "$PFX-a" psql -X -w -d "$1" -tAc 'SELECT 1' 2>&1)"
}
cp_bundle() { sudo install -o "$PGUID" -m 0644 "$DIR/pki/$1.pem" "$DIR/a/spock/bundles/$2"; }
cp_bundle ca-x zagros-x.pem
if peer_try "${DSN_B//zagros-b.pem/zagros-x.pem}"; then fail "a third CA's bundle verified b"; fi
grep -q 'certificate verify failed' <<<"$out" || fail "third-CA bundle refused for another reason: $out"
if peer_try "${DSN_B//hostaddr=$B_MESH/hostaddr=$ROGUE_MESH}"; then fail "a server holding b's name from a third CA was accepted"; fi
grep -q 'certificate verify failed' <<<"$out" || fail "rogue server refused for another reason: $out"
if peer_try "${DSN_B//host=$B_NAME/host=pg.zagros-c.example.org}"; then fail "b's certificate was accepted for another name"; fi
grep -q 'does not match host name' <<<"$out" || fail "name mismatch refused for another reason: $out"
peer_try "$DSN_B" || fail "control: the DSN itself does not connect: $out"
echo "  third-CA bundle, rogue server and wrong name refused; the DSN itself connects"

echo "== 3. same-site certificate sign-in (cert map=spiffe) =="
same_site() { # same_site <cert stem or ""> [extra]  -> psql from c to a over the compose network
  local kw="host=$A_NAME hostaddr=$A_COMPOSE port=5432 dbname=$DB user=replicator sslmode=verify-full sslrootcert=/certs/ca-a.pem require_auth=scram-sha-256,none"
  [[ -z "$1" ]] || kw+=" sslcert=/certs/$1.pem sslkey=/certs/$1.key"
  out="$(docker exec "$PFX-c" psql -X -w -d "$kw ${2:-}" -tAc "${3:-SELECT 1}" 2>&1)"
}
same_site repl-a || fail "the mapped CN did not sign in: $out"
same_site repl-a "replication=true dbname=replication" "IDENTIFY_SYSTEM" || fail "the standby's replication connection was refused: $out"
if same_site ""; then fail "no client certificate signed in"; fi
grep -q 'connection requires a valid client certificate' <<<"$out" || fail "no-certificate refused for another reason: $out"
if same_site other-a; then fail "another workload's certificate signed in as replicator"; fi
grep -q 'certificate authentication failed' <<<"$out" || fail "other CN refused for another reason: $out"
if same_site repl-b; then fail "the mapped CN from site b's CA signed in at a"; fi
grep -q 'unknown ca' <<<"$out" || fail "other-CA certificate refused for another reason: $out"
echo "  mapped CN signs in (also replication from the standby address); no certificate, other CN, other CA refused"

echo "== 4. step 4 form =="
# drift-watch's own-site sign-in needs its SCRAM line here (spock_mesh_hba_scram_lines).
mkdir -p "$DIR/scratch-step4"
python3 "$HERE/render.py" hba "$DIR/scratch-step4" "$B_MESH" "$C_COMPOSE" "$COMPOSE_NET.0/24" 1 \
  "hostssl all replicator $A_MESH/32 scram-sha-256"
sudo install -o "$PGUID" -m 0644 "$DIR/scratch-step4/pg_hba.conf" "$DIR/a/spock/pg/pg_hba.conf"
q a postgres "SELECT pg_reload_conf();" >/dev/null; sleep 1
[[ "$(q a postgres "SELECT count(*) FROM pg_hba_file_rules WHERE error IS NOT NULL;")" == 0 ]] || fail "a: step 4 pg_hba.conf has a line in error"
[[ "$(q a postgres "SELECT count(*) FROM pg_hba_file_rules WHERE type = 'hostnossl' AND auth_method = 'reject' AND rule_number < (SELECT min(rule_number) FROM pg_hba_file_rules WHERE type = 'hostssl');")" == 1 ]] \
  || fail "a: the server does not read the step 4 file: $(q a postgres 'SELECT rule_number, type, database, user_name, auth_method FROM pg_hba_file_rules ORDER BY rule_number LIMIT 4;')"
[[ "$(q a postgres "SELECT count(*) FROM pg_hba_file_rules WHERE type = 'host';")" == 0 ]] || fail "a: a host line is left under step 4"
out="$(docker exec -e PGPASSWORD="$PW" "$PFX-c" psql -X -d "host=$A_COMPOSE dbname=$DB user=replicator sslmode=disable" -tAc 'SELECT 1' 2>&1)" \
  && fail "a connection without TLS signed in under step 4"
grep -q 'no encryption' <<<"$out" || fail "plain connection refused for another reason: $out"
q b "$DB" "SELECT spock.sub_disable('sub_zagros_a_zagros_b', true);" >/dev/null
q b "$DB" "SELECT spock.sub_enable('sub_zagros_a_zagros_b', true);" >/dev/null
wait_replicating b
q a "$DB" "INSERT INTO public.t VALUES (3);"; expect_rows b 3
same_site repl-a || fail "the mapped CN did not sign in under step 4: $out"
echo "  no-TLS refused; b's subscription reconnected and replicates; certificate sign-in holds"

echo "== 5. spock-dsn-verify.sh --tls =="
SPOCK_STANDBY_ADDRS="$C_COMPOSE" "$ROOT/ops/scripts/spock-dsn-verify.sh" --tls "$PFX-a" >"$DIR/verify.out" 2>&1 \
  || { cat "$DIR/verify.out"; fail "spock-dsn-verify --tls failed at a"; }
"$ROOT/ops/scripts/spock-dsn-verify.sh" --tls "$PFX-b" >"$DIR/verify.out" 2>&1 \
  || { cat "$DIR/verify.out"; fail "spock-dsn-verify --tls failed at b"; }
q a "$DB" "UPDATE spock.node_interface SET if_dsn = replace(if_dsn, 'sslmode=verify-full', 'sslmode=require') WHERE if_name = 'zagros_a';"
if "$ROOT/ops/scripts/spock-dsn-verify.sh" --tls "$PFX-a" >"$DIR/verify.out" 2>&1; then
  fail "spock-dsn-verify --tls passed with a DSN without sslmode=verify-full"
fi
grep -qi 'verify-full' "$DIR/verify.out" || { cat "$DIR/verify.out"; fail "spock-dsn-verify --tls failed for another reason"; }
q a "$DB" "UPDATE spock.node_interface SET if_dsn = replace(if_dsn, 'sslmode=require', 'sslmode=verify-full') WHERE if_name = 'zagros_a';"
echo "  passes at a (standby line live) and b; fails on a DSN without verify-full"

echo "== 6. spock-peer-tls-watch =="
WB="$DIR/watch-bundles"; mkdir -p "$WB"
cp "$DIR/pki/ca-a.pem" "$WB/zagros-a.pem"; cp "$DIR/pki/ca-b.pem" "$WB/zagros-b.pem"
peers_json() { # host form of the peers, as tasks/peers.yml derives them with TLS on
  printf '[{"name":"zagros-a","host":"%s","port":5432,"dbname":"postgres","user":"replicator","passfile":"%s","tls_name":"%s","bundle_site":"zagros-a"},{"name":"zagros-b","host":"%s","port":5432,"dbname":"postgres","user":"replicator","passfile":"%s","tls_name":"%s","bundle_site":"zagros-b"}]' \
    "$A_MESH" "$1" "$A_NAME" "$B_MESH" "$1" "$B_NAME"
}
printf 'SPOCK_DRIFT_SITE=zagros-a\nSPOCK_DRIFT_PEERS=%q\nSPOCK_DRIFT_BUNDLE_DIR=%q\nSPOCK_TLS_TEXTFILE=%q\n' \
  "$(peers_json /unused)" "$WB" "$DIR/tls.prom" >"$DIR/watch.env"
SPOCK_DRIFT_ENV_FILE="$DIR/watch.env" bash "$ROOT/ops/ansible/roles/spock-drift-watch/files/spock-peer-tls-watch.sh" >"$DIR/watch.out" 2>&1 \
  || { cat "$DIR/watch.out"; fail "spock-peer-tls-watch failed"; }
for p in zagros-a zagros-b; do
  grep -Eq "^spock_peer_tls_verified\{.*peer=\"$p\".*\} 1$" "$DIR/tls.prom" || { cat "$DIR/tls.prom"; fail "peer $p not reported verified"; }
done
grep -Eq '^spock_peer_bundle_newest_ca_days_left\{.*bundle_site="zagros-b".*\} (29|30)$' "$DIR/tls.prom" || { cat "$DIR/tls.prom"; fail "days left on b's CA not reported"; }
cp "$DIR/pki/ca-x.pem" "$WB/zagros-b.pem"
SPOCK_DRIFT_ENV_FILE="$DIR/watch.env" bash "$ROOT/ops/ansible/roles/spock-drift-watch/files/spock-peer-tls-watch.sh" >"$DIR/watch.out" 2>&1 \
  || { cat "$DIR/watch.out"; fail "spock-peer-tls-watch failed on the second run"; }
grep -Eq '^spock_peer_tls_verified\{.*peer="zagros-b".*\} 0$' "$DIR/tls.prom" || { cat "$DIR/tls.prom"; fail "b verified against another CA's bundle"; }
echo "  both peers verified, CA days left reported; 0 for b against another CA's bundle"

echo "== 7. spock-drift-watch over the TLS form =="
# psql runs in site a's container (the host has none here); a's folder is
# mounted there at its host path too, so the bundle dir and password file
# resolve the same on both sides.
mkdir -p "$DIR/bin"
printf '#!/usr/bin/env bash\nexec docker exec -i -e PGPASSWORD -e PGOPTIONS %s psql "$@"\n' "$PFX-a" >"$DIR/bin/psql"
chmod 0755 "$DIR/bin/psql"
printf 'SPOCK_DRIFT_SITE=zagros-a\nSPOCK_DRIFT_TEXTFILE=%q\nSPOCK_DRIFT_PEERS=%q\nSPOCK_DRIFT_TABLES=%q\nSPOCK_DRIFT_BUNDLE_DIR=%q\n' \
  "$DIR/drift.prom" "$(peers_json "$DIR/a/spock/replicator.pgpass" | jq -c 'map(.dbname = "netbird")')" \
  "[{\"db\":\"$DB\",\"table\":\"t\"}]" "$DIR/a/spock/bundles" >"$DIR/drift.env"
# shellcheck disable=SC2024 # the output file belongs to the runner, not root
sudo env PATH="$DIR/bin:$PATH" SPOCK_DRIFT_ENV_FILE="$DIR/drift.env" \
  bash "$ROOT/ops/ansible/roles/spock-drift-watch/files/spock-drift-watch.sh" >"$DIR/drift.out" 2>&1 \
  || { cat "$DIR/drift.out"; fail "drift-watch did not complete over TLS"; }
grep -q 'table_pair="zagros-a-vs-zagros-b/t"[^ ]* 0$' "$DIR/drift.prom" \
  || { cat "$DIR/drift.out" "$DIR/drift.prom"; fail "drift-watch made no clean compare over TLS"; }
echo "  compares a and b over verify-full + channel_binding"

echo "PASS: dsn-tls"
