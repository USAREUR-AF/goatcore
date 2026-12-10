#!/usr/bin/env bash
# The socket-identity block (ops/ansible/tasks/postgres-a-hba.yml's default
# spec, written by ops/ansible/files/postgres-a-hba.py) against a postgres-spock
# image. The server's socket directory is a named volume, so a second container
# can reach the socket as a same-machine client would. Checks:
#   - the block is written above the image's own `local all all` rule and the
#     server reports no rule error;
#   - `docker exec` as the image's user (postgres) signs in as postgres and as
#     another role, as every play's psql does;
#   - root in the server's container is refused, and so are root and uid 1000
#     in another container that reaches the socket;
#   - uid 26 in another container signs in (the OS user postgres's uid: the
#     socket's clients must not run as it);
#   - pg_isready still answers;
#   - a rerun writes nothing, and the block named with no lines gives back the
#     image's own rule.
#
#   IMAGE=ghcr.io/usareur-af/postgres-spock@sha256:<digest> ./run.sh
set -euo pipefail
cd "$(dirname "$0")"

IMAGE="${IMAGE:?set IMAGE to a postgres-spock image}"
NAME="socket-identity-$$"
VOL="$NAME-sock"
SCRIPT="../../../../ansible/files/postgres-a-hba.py"
FAILS=0
SOCK_DIR=/run/postgresql

cleanup() {
  docker rm -fv "$NAME" >/dev/null 2>&1 || true
  docker volume rm "$VOL" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker volume create "$VOL" >/dev/null
docker run -d --name "$NAME" -e POSTGRES_PASSWORD=unused -v "$VOL:$SOCK_DIR" "$IMAGE" \
  postgres -c config_file=/etc/postgresql/postgresql.conf >/dev/null
ready() { docker exec "$NAME" psql -U postgres -tAXc 'SELECT 1' >/dev/null 2>&1; }
for _ in $(seq 1 90); do ready && break; sleep 1; done
sleep 3
for _ in $(seq 1 60); do ready && break; sleep 1; done

pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
signs_in() { # signs_in <what> <command...>: the command prints 1
  local what="$1"; shift
  if [ "$("$@" 2>/dev/null)" = "1" ]; then pass "$what"; else fail "$what"; fi
}
refused() { # refused <what> <command...>: the command does not print 1
  local what="$1"; shift
  if [ "$("$@" 2>/dev/null)" = "1" ]; then fail "$what"; else pass "$what"; fi
}
spec() { # spec <with lines: 1 or 0>
  python3 -c '
import base64, json, sys
on = sys.argv[1] == "1"
anchor = r"^\s*local\s+all\s+all\s+(trust|peer\s+map=postgres-a-local)(\s|$)"
print(base64.b64encode(json.dumps({"blocks": [
  {"name": "local", "anchor": anchor, "types": ["local"], "lines": [], "ident_lines": []},
  {"name": "socket-identity", "anchor": anchor, "types": ["local"],
   "lines": ["local all all peer map=goat-socket"] if on else [],
   "ident_lines": ["goat-socket postgres all"] if on else []}]}).encode()).decode())' "$1"
}
client() { # client <uid> : psql over the shared socket as role postgres
  docker run --rm --user "$1" -v "$VOL:$SOCK_DIR:ro" --entrypoint psql "$IMAGE" \
    -h "$SOCK_DIR" -U postgres -d postgres -tAXc 'SELECT 1'
}

docker exec "$NAME" psql -U postgres -qAtXc "CREATE ROLE portal LOGIN" >/dev/null
signs_in "before the block: root in another container signs in (the opening this closes)" client 0

out="$(python3 "$SCRIPT" "$NAME" "$(spec 1)")"
case "$out" in *'"hba_changed": true'*) pass "the block is written" ;; *) fail "the block is written: $out" ;; esac
errors="$(docker exec "$NAME" psql -U postgres -tAXc "SELECT count(*) FROM pg_hba_file_rules WHERE error IS NOT NULL")"
if [ "$errors" = "0" ]; then pass "no pg_hba rule error"; else fail "pg_hba rule errors: $errors"; fi
first_local="$(docker exec "$NAME" psql -U postgres -tAXc "SELECT auth_method || ' ' || coalesce(array_to_string(options, ','), '') FROM pg_hba_file_rules WHERE type = 'local' ORDER BY line_number LIMIT 1")"
if [ "$first_local" = "peer map=goat-socket" ]; then pass "the block is the first local rule"; else fail "first local rule: $first_local"; fi

signs_in "docker exec as postgres signs in as postgres" docker exec "$NAME" psql -U postgres -tAXc 'SELECT 1'
signs_in "docker exec as postgres signs in as another role" docker exec "$NAME" psql -U portal -d postgres -tAXc 'SELECT 1'
refused "root in the server's container is refused" docker exec -u 0 "$NAME" psql -U postgres -tAXc 'SELECT 1'
refused "root in another container is refused" client 0
refused "uid 1000 in another container is refused" client 1000
signs_in "uid 26 in another container signs in (clients must not run as it)" client 26
if docker exec "$NAME" pg_isready -q -U postgres; then pass "pg_isready answers"; else fail "pg_isready"; fi

out="$(python3 "$SCRIPT" "$NAME" "$(spec 1)")"
case "$out" in *'"hba_changed": false'*) pass "a rerun writes nothing" ;; *) fail "rerun: $out" ;; esac

python3 "$SCRIPT" "$NAME" "$(spec 0)" >/dev/null
signs_in "with the block named with no lines, the image's own rule is back" docker exec "$NAME" psql -U postgres -tAXc 'SELECT 1'

echo "socket-identity: $FAILS failure(s)"
[ "$FAILS" -eq 0 ]
