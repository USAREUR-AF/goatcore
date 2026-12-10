#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The database hop on the validated module (ADR 1302 row 5), on the postgres-spock image:
#   - GOAT_PG_TLS unset: the server starts as before, with ssl off and no FIPS module mapped;
#   - GOAT_PG_TLS set to anything but off, on or required: the container exits 64;
#   - GOAT_PG_TLS=required with no certificate: the container exits 66;
#   - GOAT_PG_TLS=required with a certificate: tls-probe.sh passes every check, and the
#     loaded pg_hba rules are the TLS form (a first rule rejecting TCP without TLS, no host rule);
#   - GOAT_PG_TLS=on: TLS is served on the module and pg_hba.conf is used as it is, so a
#     connection without TLS is still accepted;
#   - unset, required and on: goat-pg-entrypoint runs goat-pg-local-ident, so pg_ident.conf
#     holds one postgres-a-local block, the first loaded local rule is the peer map, and root
#     signs in on the socket as postgres through it.
# The certificates are made here: an ECDSA P-256 CA, a server certificate for localhost, and
# a client certificate whose CN is the role probe_client.
#
#   IMAGE=postgres-spock:smoke ops/postgres/spock/tests/tls/run.sh
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE="${IMAGE:?set IMAGE to the postgres-spock image to test}"
PFX=pg-tls-$$
PORT="${PORT:-55432}"
PW=probe-$$
WORK=$(mktemp -d)
fail=0
cleanup() {
  for c in unset bad nocert required on; do docker rm -fv "$PFX-$c" >/dev/null 2>&1; done
  # server.key belongs to the container's postgres user; remove it as root in a container.
  docker run --rm -u 0 -v "$WORK:/w" --entrypoint rm "$IMAGE" -rf /w/tls >/dev/null 2>&1
  rm -rf "$WORK"
}
trap cleanup EXIT
ok() { echo "  ok   $1"; }
bad() { echo "  FAIL $1${2:+: $2}"; fail=1; }

# --- certificates ----------------------------------------------------------------------------
mkdir -p "$WORK/tls" "$WORK/client"
cd "$WORK" || exit 2
gen() { openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$1.key" -out "$1.csr" -subj "/CN=$2" 2>/dev/null &&
        printf 'subjectAltName=%s\n' "$3" > "$1.ext" &&
        openssl x509 -req -in "$1.csr" -CA ca.crt -CAkey ca.key -CAcreateserial -out "$1.crt" -days 1 -sha256 -extfile "$1.ext" 2>/dev/null; }
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout ca.key -out ca.crt -days 1 -sha256 -subj /CN=probe-ca 2>/dev/null
gen server localhost "DNS:localhost,URI:spiffe://example.org/postgres-a" || { echo "cannot make certificates" >&2; exit 2; }
gen client probe_client "URI:spiffe://example.org/ns/web/sa/probe_client" || exit 2
cp ca.crt server.crt tls/; cp server.key tls/; cp ca.crt client.crt client.key client/
chmod 0755 tls; chmod 0644 tls/*.crt; chmod 0600 tls/server.key client/client.key
docker run --rm -u 0 -v "$WORK/tls:/t" --entrypoint chown "$IMAGE" postgres /t/server.key || exit 2
cd - >/dev/null || exit 2

start() { # start <name> <port or ""> [docker run args]: start a container, wait until it serves or exits
  local c="$PFX-$1" p="$2"; shift 2
  docker run -d --name "$c" -e POSTGRES_PASSWORD="$PW" ${p:+-p "127.0.0.1:$p:5432"} "$@" "$IMAGE" \
    postgres -c config_file=/etc/postgresql/postgresql.conf >/dev/null || return 1
  for _ in $(seq 120); do
    [ "$(docker inspect -f '{{.State.Status}}' "$c" 2>/dev/null)" = exited ] && return 1
    docker exec "$c" pg_isready -q -h 127.0.0.1 2>/dev/null && return 0
    sleep 1
  done
  echo "      $c not ready after 120 s" >&2; return 1
}
exited_with() { # exited_with <name> <code>
  local c="$PFX-$1" s
  for _ in $(seq 30); do
    s="$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$c" 2>/dev/null)"
    case "$s" in exited*) [ "${s#exited }" = "$2" ]; return ;; esac
    sleep 1
  done
  return 1
}
sql() { docker exec "$PFX-$1" psql -U postgres -tAXc "$2" 2>&1; }
chained() { # chained <name>: goat-pg-local-ident ran behind goat-pg-entrypoint
  local c="$PFX-$1" got
  got="$(docker exec "$c" sh -c 'grep -cxF "# --- BEGIN goat postgres-a-local ---" "$PGDATA/pg_ident.conf"' 2>&1)"
  [ "$got" = 1 ] && ok "pg_ident.conf holds one postgres-a-local block" || bad "pg_ident.conf holds one postgres-a-local block" "$got"
  got="$(sql "$1" "SELECT auth_method || ' ' || array_to_string(options, ',') FROM pg_hba_file_rules WHERE type = 'local' ORDER BY rule_number LIMIT 1")"
  [ "$got" = "peer map=postgres-a-local" ] && ok "first local rule is the peer map" || bad "first local rule is the peer map" "$got"
  got="$(docker exec -u 0 "$c" psql -h /var/run/postgresql -U postgres -d postgres -tAXc 'SELECT current_user' 2>&1)"
  [ "$got" = postgres ] && ok "root signs in on the socket as postgres" || bad "root signs in on the socket as postgres" "$got"
}

echo "GOAT_PG_TLS unset"
if start unset ""; then
  [ "$(sql unset 'SHOW ssl')" = off ] && ok "ssl is off" || bad "ssl is off" "$(sql unset 'SHOW ssl')"
  pm="$(docker exec "$PFX-unset" sh -c 'head -1 "$PGDATA/postmaster.pid"')"
  docker exec "$PFX-unset" grep -q 'fips\.so' "/proc/$pm/maps" && bad "no FIPS module mapped" || ok "no FIPS module mapped"
  chained unset
else bad "starts" "$(docker logs "$PFX-unset" 2>&1 | tail -3)"; fi

echo "GOAT_PG_TLS=yes"
docker run -d --name "$PFX-bad" -e POSTGRES_PASSWORD="$PW" -e GOAT_PG_TLS=yes "$IMAGE" >/dev/null
exited_with bad 64 && ok "exits 64" || bad "exits 64" "$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$PFX-bad")"

echo "GOAT_PG_TLS=required, no certificate"
docker run -d --name "$PFX-nocert" -e POSTGRES_PASSWORD="$PW" -e GOAT_PG_TLS=required "$IMAGE" >/dev/null
exited_with nocert 66 && ok "exits 66" || bad "exits 66" "$(docker logs "$PFX-nocert" 2>&1 | tail -2)"

echo "GOAT_PG_TLS=required"
# The image's pg_hba.conf has no rule for probe_client, and a published port reaches the
# server from the bridge gateway, not loopback: the source given to goat-pg-hba-tls is the
# image's file with one host line for probe_client added.
docker run --rm --entrypoint cat "$IMAGE" /etc/postgresql/pg_hba.conf > "$WORK/pg_hba-source.conf" || exit 2
echo 'host all probe_client 0.0.0.0/0 scram-sha-256' >> "$WORK/pg_hba-source.conf"
chmod 0644 "$WORK/pg_hba-source.conf"
if start required "$PORT" -e GOAT_PG_TLS=required -v "$WORK/tls:/etc/postgresql/tls:ro" \
     -e GOAT_PG_HBA_SOURCE=/etc/postgresql/pg_hba-source.conf \
     -v "$WORK/pg_hba-source.conf:/etc/postgresql/pg_hba-source.conf:ro"; then
  sql required "CREATE ROLE probe_client LOGIN PASSWORD '$PW'" >/dev/null
  chained required
  first="$(sql required "SELECT type || ' ' || coalesce(address, '') || ' ' || auth_method FROM pg_hba_file_rules WHERE type <> 'local' ORDER BY rule_number LIMIT 1")"
  [ "$first" = "hostnossl all reject" ] && ok "first TCP rule rejects connections without TLS" || bad "first TCP rule rejects connections without TLS" "$first"
  n="$(sql required "SELECT count(*) FROM pg_hba_file_rules WHERE type = 'host' OR error IS NOT NULL")"
  [ "$n" = 0 ] && ok "no host rule and no rule in error" || bad "no host rule and no rule in error" "$n"
  n="$(sql required "SELECT count(*) FROM pg_hba_file_rules WHERE type = 'hostssl' AND NOT ('clientcert=verify-full' = ANY (coalesce(options, '{}')))")"
  [ "$n" = 0 ] && ok "every hostssl rule has clientcert=verify-full" || bad "every hostssl rule has clientcert=verify-full" "$n"
  if PGPASSWORD="$PW" bash "$HERE/tls-probe.sh" --container "$PFX-required" --host localhost --port "$PORT" \
       --ca "$WORK/client/ca.crt" --cert "$WORK/client/client.crt" --key "$WORK/client/client.key" \
       --user probe_client | sed 's/^/  /'; [ "${PIPESTATUS[0]}" = 0 ]; then ok "tls-probe.sh"; else bad "tls-probe.sh"; fi
else bad "starts" "$(docker logs "$PFX-required" 2>&1 | tail -5)"; fi
docker rm -fv "$PFX-required" >/dev/null 2>&1

echo "GOAT_PG_TLS=on"
if start on "$PORT" -e GOAT_PG_TLS=on -v "$WORK/tls:/etc/postgresql/tls:ro"; then
  [ "$(sql on 'SHOW ssl')" = on ] && ok "ssl is on" || bad "ssl is on"
  chained on
  got="$(docker run --rm --network host -e PGPASSWORD="$PW" --entrypoint psql "$IMAGE" \
          "host=localhost port=$PORT user=postgres dbname=postgres sslmode=disable" -tAXc 'SELECT 1' 2>&1)"
  [ "$got" = 1 ] && ok "pg_hba.conf used as it is (sslmode=disable accepted)" || bad "pg_hba.conf used as it is" "$got"
else bad "starts" "$(docker logs "$PFX-on" 2>&1 | tail -5)"; fi

[ "$fail" = 0 ] && echo "all passed" || echo "FAILED"
exit "$fail"
