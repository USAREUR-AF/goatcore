#!/usr/bin/env bash
# Same-machine clients on postgres-a's Unix socket (ADR 1323 decision 2):
# ops/ansible/tasks/postgres-a-hba.yml renders postgres_a_socket_clients into
# its `local` block, one `local <database> <role> scram-sha-256` line each,
# above the socket-identity block. Run with ansible-playbook against a
# postgres-spock container whose socket directory is the postgres-a-run
# volume, the way ops/compose/mgmt-host/docker-compose.yml mounts it. Checks:
#   - the task writes the clients' lines above `local all all peer
#     map=goat-socket`, and a rerun changes nothing;
#   - a client container (uid 1000) with the volume mounted read-only signs in
#     as its role, to its database, with its password;
#   - it is refused with no password, with its password as another listed
#     role, as postgres, and as its role to another database;
#   - root and uid 1000 in a container on the volume are refused as postgres;
#   - the task refuses a client whose uid is 0 or 26 (26 is the OS user
#     postgres, whom the socket-identity rule admits as any role), and writes
#     nothing;
#   - a client added after the socket-identity block is already in the file
#     still lands above it.
#
# Needs ansible-playbook.
#
#   IMAGE=ghcr.io/usareur-af/postgres-spock@sha256:<digest> ./run.sh
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$(cd ../../../../.. && pwd)"

IMAGE="${IMAGE:?set IMAGE to a postgres-spock image}"
NAME="socket-clients-$$"
VOL="$NAME-run"
WORK="$(mktemp -d)"
SOCK=/run/postgresql
FAILS=0

cleanup() {
  docker rm -fv "$NAME" >/dev/null 2>&1 || true
  docker volume rm "$VOL" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

expect() { # expect <what> <got> <want>
  if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got [$2], want [$3]"; FAILS=$((FAILS + 1)); fi
}

docker volume create "$VOL" >/dev/null
docker run -d --name "$NAME" -e POSTGRES_PASSWORD=unused -v "$VOL:$SOCK" "$IMAGE" \
  postgres -c config_file=/etc/postgresql/postgresql.conf >/dev/null
ready() { docker exec "$NAME" psql -U postgres -tAXc 'SELECT 1' >/dev/null 2>&1; }
for _ in $(seq 1 90); do ready && break; sleep 1; done
sleep 3
for _ in $(seq 1 60); do ready && break; sleep 1; done

q() { docker exec "$NAME" psql -U postgres -d postgres -tAXq -c "$1"; }
q "CREATE ROLE probe_one LOGIN PASSWORD 'probe-one-password'"
q "CREATE ROLE probe_two LOGIN PASSWORD 'probe-two-password'"
q "CREATE DATABASE probe_one_db"
q "CREATE DATABASE probe_two OWNER probe_two"

# tasks/postgres-a-hba.yml's default run, with the clients given.
play() { # play <clients as JSON>: prints the play's output, exits with its status
  ln -sfn "$ROOT/ops/ansible/files" "$WORK/files"
  cat > "$WORK/play.yml" <<PLAY
- hosts: localhost
  connection: local
  gather_facts: false
  vars:
    postgres_a_container: $NAME
    postgres_a_socket_clients: $1
  tasks:
    - ansible.builtin.include_tasks: $ROOT/ops/ansible/tasks/postgres-a-hba.yml
PLAY
  ANSIBLE_NOCOLOR=1 ansible-playbook -i localhost, -e ansible_python_interpreter="$(command -v python3)" \
    "$WORK/play.yml" 2>&1
}
client() { # client <uid> <role> <database> [password]: current_user, or the refusal
  local out
  if out="$(docker run --rm -u "$1" -e PGPASSWORD="${4:-}" -v "$VOL:$SOCK:ro" --entrypoint psql "$IMAGE" \
      -w -h "$SOCK" -U "$2" -d "$3" -tAXc 'SELECT current_user' 2>&1)"; then
    echo "ok $out"
  else
    echo "$out" | grep -oE '(password|Peer) authentication failed for user "[^"]*"|no password supplied|no pg_hba.conf entry' | head -1
  fi
}
local_rules() {
  q "SELECT string_agg(array_to_string(database, ',') || ' ' || array_to_string(user_name, ',') || ' ' || auth_method || coalesce(' ' || array_to_string(options, ' '), ''), '|' ORDER BY line_number) FROM pg_hba_file_rules WHERE type = 'local'"
}

# --- The socket-identity block alone, then a client added -------------------
if OUT="$(play '[]')"; then R=0; else R=$?; fi
expect "with no clients the task runs" "$R" "0"
[ "$R" = 0 ] || echo "$OUT" | tail -20

CLIENTS='[{"name": "client-one", "database": "probe_one_db", "role": "probe_one", "uid": 1000},
          {"name": "client-two", "database": "probe_two", "role": "probe_two", "uid": 1001}]'
if OUT="$(play "$CLIENTS")"; then R=0; else R=$?; fi
expect "with two clients the task runs" "$R" "0"
[ "$R" = 0 ] || echo "$OUT" | tail -20
RULES="$(local_rules)"
expect "the clients' lines come first, then the socket-identity rule" \
  "$(echo "$RULES" | cut -d'|' -f1-3)" \
  "probe_one_db probe_one scram-sha-256|probe_two probe_two scram-sha-256|all all peer map=goat-socket"
if OUT="$(play "$CLIENTS")"; then R=0; else R=$?; fi
expect "a rerun changes nothing" "$(echo "$OUT" | grep -oE 'changed=[0-9]+' | tail -1)" "changed=0"
expect "no pg_hba rule error" "$(q "SELECT count(*) FROM pg_hba_file_rules WHERE error IS NOT NULL")" "0"

# --- Sign-ins from another container on the volume, mounted read-only -------
expect "a client signs in as its role to its database with its password" \
  "$(client 1000 probe_one probe_one_db probe-one-password)" "ok probe_one"
expect "the other client signs in as its own role" \
  "$(client 1001 probe_two probe_two probe-two-password)" "ok probe_two"
expect "a client with no password is refused" \
  "$(client 1000 probe_one probe_one_db)" "no password supplied"
expect "a client's password does not sign in as another listed role" \
  "$(client 1000 probe_two probe_two probe-one-password)" 'password authentication failed for user "probe_two"'
expect "a client's role to a database it is not listed for is refused" \
  "$(client 1000 probe_one probe_two probe-one-password)" 'Peer authentication failed for user "probe_one"'
expect "a client is refused as postgres" \
  "$(client 1000 postgres postgres probe-one-password)" 'Peer authentication failed for user "postgres"'
expect "root in a container on the volume is refused as postgres" \
  "$(client 0 postgres postgres)" 'Peer authentication failed for user "postgres"'
expect "docker exec as postgres still signs in" "$(q 'SELECT current_user')" "postgres"

# --- Entries the task refuses -----------------------------------------------
BEFORE="$(local_rules)"
for uid in 0 26; do
  if OUT="$(play "[{\"name\": \"bad\", \"database\": \"probe_one_db\", \"role\": \"probe_one\", \"uid\": $uid}]")"; then R=0; else R=$?; fi
  expect "a client with uid $uid is refused" "$R" "2"
  expect "naming the uid" "$(echo "$OUT" | grep -c "uid $uid" | sed 's/^[1-9][0-9]*$/yes/')" "yes"
done
expect "a refused run writes nothing" "$(local_rules)" "$BEFORE"

echo "socket-clients: $FAILS failure(s)"
[ "$FAILS" -eq 0 ]
