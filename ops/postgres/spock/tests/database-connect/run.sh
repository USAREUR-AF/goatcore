#!/usr/bin/env bash
# ops/ansible/postgres-a-connect.yml against a postgres-spock image: each
# database admits only its owner, superusers and the roles named for it.
# Checks:
#   - the preview writes nothing;
#   - a session open now of a role that would lose CONNECT refuses the run,
#     naming it, and nothing is written;
#   - applied: each named role connects to its database and is refused CONNECT
#     to another; a database's owner connects to it; a role named nowhere is
#     refused everywhere; monitoring connects to every database named for it;
#     PUBLIC holds no CREATE on schema public; a rerun changes nothing.
#
# Needs ansible-playbook.
#
#   IMAGE=ghcr.io/usareur-af/postgres-spock@sha256:<digest> ./run.sh
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$(cd ../../../../.. && pwd)"

IMAGE="${IMAGE:?set IMAGE to a postgres-spock image}"
NAME="database-connect-$$"
WORK="$(mktemp -d)"
FAILS=0

cleanup() {
  docker rm -fv "$NAME" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

expect() { # expect <what> <got> <want>
  if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got [$2], want [$3]"; FAILS=$((FAILS + 1)); fi
}

docker run -d --name "$NAME" -e POSTGRES_PASSWORD=unused "$IMAGE" \
  postgres -c config_file=/etc/postgresql/postgresql.conf >/dev/null
ready() { docker exec "$NAME" psql -U postgres -tAXc 'SELECT 1' >/dev/null 2>&1; }
for _ in $(seq 1 90); do ready && break; sleep 1; done
sleep 3
for _ in $(seq 1 60); do ready && break; sleep 1; done

q() { docker exec "$NAME" psql -U postgres -d "${2:-postgres}" -tAXq -v ON_ERROR_STOP=1 -c "$1"; }
for r in probe_monitor probe_audit probe_store probe_other; do
  q "CREATE ROLE $r LOGIN PASSWORD '$r-password'"
done
q "CREATE DATABASE probe_one"
q "CREATE DATABASE probe_two"
q "CREATE DATABASE probe_store OWNER probe_store"

# A connection as <role> to <database> over TCP inside the container.
conn() { # conn <role> <database> -> ok, or the refusal
  local out
  if out="$(docker exec -e PGPASSWORD="$1-password" "$NAME" psql -h 127.0.0.1 -U "$1" -d "$2" -tAXc 'SELECT 1' 2>&1)"; then
    echo ok
  else
    echo "$out" | grep -oE 'permission denied for database "[^"]*"' | head -1
  fi
}

MAP='{"probe_one": ["probe_monitor", "probe_audit"], "probe_two": ["probe_monitor"],
      "probe_store": ["probe_monitor"], "probe_absent": ["probe_monitor"]}'
play() { # play <apply: true|false>: prints the play's output, exits with its status
  ln -sfn "$ROOT/ops/ansible/files" "$WORK/files"
  cp "$ROOT/ops/ansible/postgres-a-connect.yml" "$WORK/play.yml"
  ANSIBLE_NOCOLOR=1 ansible-playbook -i localhost, -c local -e target=localhost -e ansible_become=false \
    -e ansible_python_interpreter="$(command -v python3)" -e postgres_a_container="$NAME" \
    -e "{\"postgres_a_database_connect\": $MAP, \"postgres_a_connect_apply\": $1}" \
    "$WORK/play.yml" 2>&1
}

# --- Preview ------------------------------------------------------------------
if OUT="$(play false)"; then R=0; else R=$?; fi
expect "the preview runs" "$R" "0"
[ "$R" = 0 ] || echo "$OUT" | tail -20
expect "the preview writes nothing: a role named nowhere still connects" "$(conn probe_other probe_one)" "ok"
expect "the preview names the grant it would make" \
  "$(echo "$OUT" | grep -c "probe_audit" | sed 's/^[1-9][0-9]*$/yes/')" "yes"

# --- A session that would be cut off refuses the run -------------------------
docker exec -d -e PGPASSWORD=probe_other-password "$NAME" \
  psql -h 127.0.0.1 -U probe_other -d probe_two -tAXc 'SELECT pg_sleep(60)'
for _ in $(seq 1 20); do
  [ "$(q "SELECT count(*) FROM pg_stat_activity WHERE usename = 'probe_other'")" != 0 ] && break
  sleep 0.5
done
if OUT="$(play true)"; then R=0; else R=$?; fi
expect "a session of a role that would lose CONNECT refuses the run" "$R" "2"
expect "naming the role and database" \
  "$(echo "$OUT" | grep -c "probe_other in probe_two" | sed 's/^[1-9][0-9]*$/yes/')" "yes"
expect "the refused run writes nothing" "$(conn probe_other probe_one)" "ok"
q "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = 'probe_other'" >/dev/null
sleep 1

# --- Apply --------------------------------------------------------------------
if OUT="$(play true)"; then R=0; else R=$?; fi
expect "the run applies" "$R" "0"
[ "$R" = 0 ] || echo "$OUT" | tail -20
expect "a named role connects to its database" "$(conn probe_audit probe_one)" "ok"
expect "a named role is refused CONNECT to another database" "$(conn probe_audit probe_two)" \
  'permission denied for database "probe_two"'
expect "a database's owner connects to it" "$(conn probe_store probe_store)" "ok"
expect "the owner is refused CONNECT to another database" "$(conn probe_store probe_one)" \
  'permission denied for database "probe_one"'
expect "a role named nowhere is refused" "$(conn probe_other probe_one)" 'permission denied for database "probe_one"'
for db in probe_one probe_two probe_store; do
  expect "monitoring connects to $db" "$(conn probe_monitor "$db")" "ok"
  expect "PUBLIC holds no CREATE on schema public in $db" \
    "$(q "SELECT has_schema_privilege('public', 'public', 'CREATE')" "$db")" "f"
done
expect "a database not named stays open" "$(conn probe_other postgres)" "ok"
if OUT="$(play true)"; then R=0; else R=$?; fi
expect "a rerun changes nothing" "$(echo "$OUT" | grep -oE 'changed=[0-9]+' | tail -1)" "changed=0"

echo "database-connect: $FAILS failure(s)"
[ "$FAILS" -eq 0 ]
