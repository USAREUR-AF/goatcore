#!/usr/bin/env bash
# tasks/hub-record.yml against a real Postgres (a throwaway container): it
# records the hub and epoch the play names, replaces them on a re-run, empties
# the record when goatnet_hub_site is unset, and leaves a login that owns the
# database unable to read or write it. Each case's own result is checked.
set -u
cd "$(dirname "$0")" || exit 1
DOCKER="$(command -v docker)" || { echo "SKIP: no docker"; exit 0; }
command -v ansible-playbook >/dev/null || { echo "SKIP: no ansible-playbook"; exit 0; }
PG="hub-record-test-$$"
export HUB_RECORD_DOCKER="$DOCKER" HUB_RECORD_PG="$PG"
export PATH="$PWD/bin:$PATH" ANSIBLE_LOCALHOST_WARNING=False ANSIBLE_INVENTORY_UNPARSED_WARNING=False
trap '"$DOCKER" rm -f "$PG" >/dev/null 2>&1' EXIT
"$DOCKER" run -d --name "$PG" -e POSTGRES_PASSWORD=hub-record-test "${HUB_RECORD_IMAGE:-postgres:16}" >/dev/null || exit 1
for _ in $(seq 60); do "$DOCKER" exec "$PG" pg_isready -h 127.0.0.1 -U postgres >/dev/null 2>&1 && break; sleep 1; done
sql() { "$DOCKER" exec -i "$PG" psql -U "${2:-postgres}" -d portal_registry -tAXq -c "$1" 2>&1; }
"$DOCKER" exec "$PG" psql -U postgres -qc "CREATE ROLE portal LOGIN" -c "CREATE DATABASE portal_registry OWNER portal" >/dev/null || exit 1
fail=0
check() { # check <name> <want> <got>
  if [[ "$3" == "$2" ]]; then echo "  ok   $1"; else echo "  FAIL $1: got [$3], want [$2]"; fail=1; fi
}
play() { ansible-playbook -i localhost, playbook.yml "$@" > "$PG.log" 2>&1 || { sed -n '1,200p' "$PG.log"; fail=1; }; }
E=0123456789abcdef0123456789abcdef
play -e goatnet_hub_site=site_a -e goatnet_hub_epoch=$E
check "records the hub and epoch" "site_a|$E" "$(sql 'SELECT site, epoch FROM goat_installer.hub')"
play -e goatnet_hub_site=site_b
check "a re-run replaces the record" "site_b|" "$(sql 'SELECT site, coalesce(epoch, $$$$) FROM goat_installer.hub')"
check "the readers return it" "site_b" "$(sql 'SELECT goat_installer.hub_site()' portal)"
w="$(sql "UPDATE goat_installer.hub SET site = 'site_c'" portal)"
check "the database owner's login cannot write it" "denied" "$([[ "$w" == *"permission denied"* ]] && echo denied || echo "$w")"
r="$(sql 'SELECT site FROM goat_installer.hub' portal)"
check "the database owner's login cannot read the table" "denied" "$([[ "$r" == *"permission denied"* ]] && echo denied || echo "$r")"
play
check "goatnet_hub_site unset empties it" "0" "$(sql 'SELECT count(*) FROM goat_installer.hub')"
rm -f "$PG.log"
exit "$fail"
