#!/usr/bin/env bash
# ops/ansible/files/postgres-a-hba.py against a postgres-spock image, on the
# image's own postgresql.conf and pg_hba.conf as production runs them
# (ops/compose/mgmt-host/docker-compose.yml). Checks:
#   - the local block and the ident block are written, Postgres reloads, and
#     the script's own checks pass (no rule errors, the block above its
#     anchor);
#   - the block matches first: an OS user its map names logs in as the mapped
#     role over the socket, and an OS user the map does not name is refused;
#   - a rerun writes nothing and the file is unchanged;
#   - a line added after the writer is a loaded rule after its reload, and is
#     still in the file after the next writer run;
#   - with the lists emptied the blocks are gone and both OS users log in as
#     before.
#
#   IMAGE=ghcr.io/usareur-af/postgres-spock@sha256:<digest> ./run.sh

set -euo pipefail
cd "$(dirname "$0")"

IMAGE="${IMAGE:?set IMAGE to a postgres-spock image}"
NAME="hba-writer-$$"
SCRIPT="../../../../ansible/files/postgres-a-hba.py"
FAILS=0

cleanup() { docker rm -fv "$NAME" >/dev/null 2>&1 || true; }
trap cleanup EXIT

docker run -d --name "$NAME" -e POSTGRES_PASSWORD=unused "$IMAGE" \
  postgres -c config_file=/etc/postgresql/postgresql.conf >/dev/null
for _ in $(seq 1 90); do
  if docker exec "$NAME" psql -U postgres -tAXc 'SELECT 1' >/dev/null 2>&1; then break; fi
  sleep 1
done
sleep 2
for _ in $(seq 1 30); do
  if docker exec "$NAME" psql -U postgres -tAXc 'SELECT 1' >/dev/null 2>&1; then break; fi
  sleep 1
done

q() { docker exec -u postgres "$NAME" psql -U postgres -d postgres -tAXq -c "$1"; }
expect() { # expect <what> <got> <want>
  if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got [$2], want [$3]"; FAILS=$((FAILS + 1)); fi
}
spec() { # spec <local line or empty> <ident line or empty>
  python3 -c '
import base64, json, sys
local, ident = sys.argv[1], sys.argv[2]
print(base64.b64encode(json.dumps({
  "hba_blocks": [{"name": "local", "anchor": r"^\s*local\s+all\s+all\s+trust(\s|$)",
                  "types": ["local"], "lines": [local] if local else []}],
  "ident_lines": [ident] if ident else []}).encode()).decode())' "$1" "$2"
}
writer() { python3 "$SCRIPT" "$NAME" "$(spec "$1" "$2")"; }
as_os_user() { # as_os_user <uid> -> ok, or the first line of the refusal
  local out
  if out="$(docker exec -u "$1" "$NAME" psql -U probe_app -d probe_app -tAXc 'SELECT current_user' 2>&1)"; then
    echo "ok $out"
  else
    echo "$out" | grep -o 'Peer authentication failed for user "[^"]*"' | head -1
  fi
}

q "CREATE ROLE probe_app LOGIN" >/dev/null
q "CREATE DATABASE probe_app OWNER probe_app" >/dev/null
HBA="$(q 'SHOW hba_file')"
IDENT="$(q 'SHOW ident_file')"
expect "before the writer, root logs in as probe_app" "$(as_os_user 0)" "ok probe_app"

LOCAL="local probe_app probe_app peer map=probe"
MAP="probe postgres probe_app"
expect "first run changes both files" "$(writer "$LOCAL" "$MAP")" '{"hba_changed": true, "ident_changed": true}'
expect "the mapped OS user (postgres) logs in as probe_app" "$(as_os_user 26)" "ok probe_app"
expect "an OS user the map does not name (root) is refused by the block" "$(as_os_user 0)" \
  'Peer authentication failed for user "probe_app"'
BLOCK_LINE="$(q "SELECT line_number FROM pg_hba_file_rules WHERE 'probe_app' = ANY(user_name) AND type = 'local'")"
TRUST_LINE="$(q "SELECT min(line_number) FROM pg_hba_file_rules WHERE type = 'local' AND database = '{all}' AND user_name = '{all}'")"
expect "the block's rule is above the first local all/all rule" "$([ "$BLOCK_LINE" -lt "$TRUST_LINE" ] && echo yes)" "yes"

BEFORE="$(docker exec "$NAME" cat "$HBA")"
expect "a rerun changes nothing" "$(writer "$LOCAL" "$MAP")" '{"hba_changed": false, "ident_changed": false}'
expect "a rerun leaves the file as it was" "$(docker exec "$NAME" cat "$HBA")" "$BEFORE"
expect "one local block" "$(docker exec "$NAME" grep -c 'BEGIN goat local' "$HBA")" "1"

APPENDED="host probe_app probe_app 192.0.2.0/24 scram-sha-256"
docker exec -u 0 "$NAME" sh -c "echo '$APPENDED' >> '$HBA'"
q 'SELECT pg_reload_conf()' >/dev/null
expect "a line appended after the writer is a loaded rule" \
  "$(q "SELECT count(*) FROM pg_hba_file_rules WHERE type = 'host' AND 'probe_app' = ANY(user_name) AND error IS NULL")" "1"
expect "the next writer run keeps it" "$(writer "$LOCAL" "$MAP")" '{"hba_changed": false, "ident_changed": false}'
expect "it is still in the file" "$(docker exec "$NAME" grep -cxF "$APPENDED" "$HBA")" "1"

expect "emptied lists take the blocks out" "$(writer "" "")" '{"hba_changed": true, "ident_changed": true}'
expect "no block left in pg_hba.conf" "$(docker exec "$NAME" grep -c 'goat local' "$HBA" || true)" "0"
expect "no block left in pg_ident.conf" "$(docker exec "$NAME" grep -c 'goat ident' "$IDENT" || true)" "0"
expect "root logs in as probe_app again" "$(as_os_user 0)" "ok probe_app"

if [ "$FAILS" -gt 0 ]; then echo "$FAILS failed"; exit 1; fi
echo "all passed"
