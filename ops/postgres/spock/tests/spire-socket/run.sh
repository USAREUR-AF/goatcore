#!/usr/bin/env bash
# spire-server's datastore over postgres-a's Unix socket
# (ops/ansible/roles/spire/tasks/datastore-socket.yml), on postgres-a and
# spire-server as ops/compose/mgmt-host/docker-compose.yml and
# docker-compose.spire.yml define them (derive.py keeps what matters here).
# Checks:
#   - `up spire-server` on a new project starts postgres-a first, so the
#     postgres-a-run volume is owned by postgres (uid 26); a spire-server
#     started with --no-deps leaves it owned by root until postgres-a's
#     container is created, which gives the still-empty volume postgres's
#     owner; a volume that is root-owned and not empty keeps its owner,
#     postgres-a cannot start on it, and the role's tasks (datastore-socket.yml,
#     run with ansible-playbook) refuse it at the volume owner check, before
#     the socket-peer block;
#   - on the volume postgres-a created, the role's tasks write the socket-peer
#     block (through ops/ansible/files/postgres-a-hba.py): postgres (uid 26) and root log in as
#     postgres over the socket, spire-server's uid logs in as spire and is
#     refused as postgres, and an OS user the map does not name is refused;
#   - spire-server, configured with the role's socket connection string, is
#     healthy, and its session in pg_stat_activity is user spire over the socket.
#
# When IMAGE has no passwd entry for uid 1000, postgres-a gets a copy of the
# image's /etc/passwd with spire-server:x:1000:61000 added, the entry the
# image carries for spire_datastore_socket.
#
# Needs ansible-playbook and sudo (the role reads the volume's owner on the host).
#
#   IMAGE=ghcr.io/usareur-af/postgres-spock@sha256:<digest> ./run.sh

set -euo pipefail
cd "$(dirname "$0")"
HERE="$(pwd)"
ROOT="$(cd ../../../../.. && pwd)"

IMAGE="${IMAGE:?set IMAGE to a postgres-spock image}"
P="spire-socket-$$"
WORK="$(mktemp -d)"
FAILS=0
PG="$P-postgres-a"
SPIRE="$P-spire-server"

cleanup() {
  for proj in "$P" "$P-nodeps"; do
    if [ -f "$WORK/$proj.json" ]; then
      docker compose -f "$WORK/$proj.json" down -v --remove-orphans >/dev/null 2>&1 || true
    fi
  done
  rm -rf "$WORK"
}
trap cleanup EXIT

expect() { # expect <what> <got> <want>
  if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got [$2], want [$3]"; FAILS=$((FAILS + 1)); fi
}

# The connection string the role renders with spire_datastore_socket true
# (roles/spire/templates/server.conf.j2).
cat > "$WORK/server.conf" <<'CONF'
server {
    bind_address = "0.0.0.0"
    bind_port = "8081"
    trust_domain = "zagros.example.org"
    data_dir = "/opt/spire/data/server"
    log_level = "INFO"
}
plugins {
    DataStore "sql" {
        plugin_data {
            database_type     = "postgres"
            connection_string = "dbname=spire user=spire host=/run/postgresql sslmode=disable"
        }
    }
    NodeAttestor "join_token" {
        plugin_data {}
    }
    KeyManager "memory" {
        plugin_data {}
    }
}
CONF
chmod 0644 "$WORK/server.conf"

PASSWD_ARG=""
if ! docker run --rm --entrypoint getent "$IMAGE" passwd 1000 >/dev/null 2>&1; then
  docker run --rm --entrypoint cat "$IMAGE" /etc/passwd > "$WORK/passwd"
  echo "spire-server:x:1000:61000::/nonexistent:/usr/sbin/nologin" >> "$WORK/passwd"
  chmod 0644 "$WORK/passwd"
  PASSWD_ARG="$WORK/passwd"
  echo "NOTE $IMAGE has no passwd entry for uid 1000; postgres-a gets one added"
fi

derive() { # derive <project>
  env -i PATH="$PATH" HOME="${HOME:-/tmp}" \
    POSTGRES_SUPERUSER_PASSWORD=probe-superuser-password POSTGRES_SPOCK_IMAGE="$IMAGE" \
    SIGNAL_SERVER_IMAGE="$IMAGE" MGMT_HOST_BOOTSTRAP_IMAGE="$IMAGE" SPIRE_DB_PASSWORD=unused \
    SPIRE_DATASTORE_SOCKET_VOLUME=postgres-a-run \
    docker compose --project-directory "$WORK" -p "$1" \
      -f "$ROOT/ops/compose/mgmt-host/docker-compose.yml" \
      -f "$ROOT/ops/compose/mgmt-host/docker-compose.spire.yml" config --format json 2>/dev/null |
    python3 "$HERE/derive.py" "$1" "$WORK/server.conf" ${PASSWD_ARG:+"$PASSWD_ARG"} > "$WORK/$1.json"
}
volume_owner() { # volume_owner <project>
  docker run --rm -v "$1_postgres-a-run:/v" --entrypoint stat "$IMAGE" -c %u /v
}

# roles/spire/tasks/datastore-socket.yml with spire_datastore_socket true,
# against the container named; prints the play's output, exits with its status.
role_checks() { # role_checks <postgres-a container>
  ln -sfn "$ROOT/ops/ansible/files" "$WORK/files"
  cat > "$WORK/play.yml" <<PLAY
- hosts: localhost
  connection: local
  gather_facts: false
  become: true
  vars:
    role_path: $ROOT/ops/ansible/roles/spire
    spire_datastore_socket: true
    spire_container_uid: 1000
    spire_db_user: spire
    postgres_a_uid: 26
    postgres_a_container: $1
  tasks:
    - ansible.builtin.include_tasks: $ROOT/ops/ansible/roles/spire/tasks/datastore-socket.yml
PLAY
  ANSIBLE_NOCOLOR=1 ansible-playbook -i localhost, "$WORK/play.yml" 2>&1
}

# --- Who owns the volume ---------------------------------------------------
derive "$P-nodeps"
docker compose -f "$WORK/$P-nodeps.json" up -d --no-deps spire-server >/dev/null 2>&1 || true
expect "spire-server started alone leaves the volume owned by root" "$(volume_owner "$P-nodeps")" "0"
# Docker gives an empty volume the owner of the image's directory when a
# container that has it mounts the volume; spire-server writes nothing there.
docker compose -f "$WORK/$P-nodeps.json" create postgres-a >/dev/null 2>&1 || true
expect "postgres-a's create gives the still-empty volume postgres's owner" "$(volume_owner "$P-nodeps")" "26"
docker compose -f "$WORK/$P-nodeps.json" down -v >/dev/null 2>&1

# A volume that is root-owned and not empty when postgres-a mounts it keeps
# its owner: the case the role's owner check refuses.
derive "$P-nodeps"
docker compose -f "$WORK/$P-nodeps.json" up -d --no-deps spire-server >/dev/null 2>&1 || true
docker run --rm -u 0 -v "$P-nodeps_postgres-a-run:/v" --entrypoint touch "$IMAGE" /v/stray
docker compose -f "$WORK/$P-nodeps.json" up -d --no-deps postgres-a >/dev/null 2>&1 || true
sleep 5
expect "a root-owned volume that is not empty stays root-owned" "$(volume_owner "$P-nodeps")" "0"
expect "postgres-a cannot start on it" \
  "$(docker logs "$P-nodeps-postgres-a" 2>&1 | grep -c 'could not create lock file "/run/postgresql/' | sed 's/^[1-9][0-9]*$/yes/')" "yes"
if OUT="$(role_checks "$P-nodeps-postgres-a")"; then R=0; else R=$?; fi
expect "the role refuses it" "$R" "2"
expect "by the volume owner check, naming uid 0" \
  "$(echo "$OUT" | grep -c 'postgres-a-run volume .* is owned by uid 0, not 26' | sed 's/^[1-9][0-9]*$/yes/')" "yes"
expect "before the socket-peer block is written" "$(echo "$OUT" | grep -c 'socket-peer block' || true)" "0"
docker compose -f "$WORK/$P-nodeps.json" down -v >/dev/null 2>&1

derive "$P"
docker compose -f "$WORK/$P.json" up -d spire-server >/dev/null 2>&1 || true
expect "up spire-server starts postgres-a first: the volume is owned by uid 26" "$(volume_owner "$P")" "26"
for _ in $(seq 1 60); do
  if docker exec "$PG" psql -U postgres -tAXc 'SELECT 1' >/dev/null 2>&1; then break; fi
  sleep 1
done

q() { docker exec "$PG" psql -U postgres -d postgres -tAXq -c "$1"; }
q "CREATE ROLE spire LOGIN" >/dev/null
q "CREATE DATABASE spire OWNER spire" >/dev/null

# --- The socket-peer block, written by the role's tasks -----------------
if OUT="$(role_checks "$PG")"; then R=0; else R=$?; fi
expect "the role's checks pass and its tasks run" "$R" "0"
[ "$R" = 0 ] || echo "$OUT" | tail -20
HBA="$(q 'SHOW hba_file')"
IDENT="$(q 'SHOW ident_file')"
expect "the socket-peer block is in pg_hba.conf" \
  "$(docker exec "$PG" grep -cxF 'local all all peer map=postgres-a-local' "$HBA")" "1"
expect "its ident line names spire-server" \
  "$(docker exec "$PG" grep -cxF 'postgres-a-local spire-server spire' "$IDENT")" "1"

in_pg() { # in_pg <uid> <role> -> ok <user>, or the refusal
  local out
  if out="$(docker exec -u "$1" "$PG" psql -h /run/postgresql -U "$2" -d postgres -tAXc 'SELECT current_user' 2>&1)"; then
    echo "ok $out"
  else
    echo "$out" | grep -o 'Peer authentication failed for user "[^"]*"' | head -1
  fi
}
on_volume() { # on_volume <uid> <role> -> the same, from another container on the volume
  local out
  if out="$(docker run --rm -u "$1" -v "${P}_postgres-a-run:/run/postgresql" --entrypoint psql "$IMAGE" \
      -h /run/postgresql -U "$2" -d postgres -tAXc 'SELECT current_user' 2>&1)"; then
    echo "ok $out"
  else
    echo "$out" | grep -o 'Peer authentication failed for user "[^"]*"' | head -1
  fi
}
expect "postgres (uid 26) logs in as postgres" "$(in_pg 26 postgres)" "ok postgres"
expect "root logs in as postgres" "$(in_pg 0 postgres)" "ok postgres"
expect "spire-server's uid logs in as spire" "$(on_volume 1000 spire)" "ok spire"
expect "spire-server's uid is refused as postgres" "$(on_volume 1000 postgres)" \
  'Peer authentication failed for user "postgres"'
expect "an OS user the map does not name (daemon, uid 2) is refused as postgres" "$(on_volume 2 postgres)" \
  'Peer authentication failed for user "postgres"'

# --- spire-server on the socket ---------------------------------------------
docker restart "$SPIRE" >/dev/null
HEALTH=""
for _ in $(seq 1 30); do
  if docker exec "$SPIRE" /opt/spire/bin/spire-server healthcheck >/dev/null 2>&1; then HEALTH=ok; break; fi
  sleep 2
done
expect "spire-server is healthy on the socket connection" "$HEALTH" "ok"
expect "its sessions are user spire, every one over the socket" \
  "$(q "SELECT count(*) > 0 AND bool_and(client_port = -1) FROM pg_stat_activity WHERE usename = 'spire' AND datname = 'spire'")" "t"
if [ "$HEALTH" != ok ]; then docker logs --tail 20 "$SPIRE" 2>&1 || true; fi

if [ "$FAILS" -gt 0 ]; then echo "$FAILS failed"; exit 1; fi
echo "all passed"
