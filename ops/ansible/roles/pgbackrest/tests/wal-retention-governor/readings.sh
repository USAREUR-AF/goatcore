#!/usr/bin/env bash
# Unit test for files/wal-retention-governor.sh with a stub in place of
# docker: every postgres reading is whatever the stub answers. Needs bash only.
#
#   ops/ansible/roles/pgbackrest/tests/wal-retention-governor/readings.sh
#
# Cases:
#   r1  a reading that is not a whole number      -> its text never runs; exit 2 and no ALTER
#   r2  intervals come from the settings          -> 30s/2h give 30/7200 with no query for them
#   r3  behind 0, archive_timeout differs         -> ALTER to CONNECTED
#   r4  behind past DEGRADE, archive_timeout 60   -> ALTER to DEGRADED
#   r5  behind 0, archive_timeout already 60      -> no ALTER
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
GOV="$HERE/../../files/wal-retention-governor.sh"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
pass=0; failn=0
ok()  { echo "PASS  $1"; pass=$((pass+1)); }
bad() { echo "FAIL  $1"; failn=$((failn+1)); }

# The stub answers by the SQL it is given (the last argument) and logs it.
cat > "$T/docker" <<'STUB'
#!/usr/bin/env bash
sql=${!#}
printf '%s\n' "$sql" >> "$STUB_DIR/queries"
case "$sql" in
  *pg_is_in_recovery*) echo f ;;
  *"interval '"*)
    if [[ -n "$STUB_INTERVAL" ]]; then printf '%s\n' "$STUB_INTERVAL"
    else case "$sql" in *"'1min'"*) echo 60 ;; *"'15min'"*) echo 900 ;; *"'30s'"*) echo 30 ;; *"'2h'"*) echo 7200 ;; esac; fi ;;
  *pg_replication_slots*) printf '%s\n' "$STUB_BEHIND" ;;
  *"current_setting('archive_timeout')"*) printf '%s\n' "$STUB_CURRENT" ;;
  "ALTER SYSTEM"*) printf '%s\n' "$sql" >> "$STUB_DIR/altered" ;;
  *pg_reload_conf*) echo t ;;
esac
STUB
chmod +x "$T/docker"

# run <behind> <current> [interval answer] [CONNECTED] [DEGRADED]: sets rc.
run() {
  rm -f "$T/queries" "$T/altered" "$T/marker"
  set +e
  STUB_DIR="$T" STUB_BEHIND="$1" STUB_CURRENT="$2" STUB_INTERVAL="${3:-}" \
    WRG_DOCKER="$T/docker" WRG_CONTAINER=stub WRG_CONNECTED="${4:-1min}" WRG_DEGRADED="${5:-15min}" \
    WRG_DEGRADE_SEGMENTS=4 WRG_RECOVER_SEGMENTS=1 "$GOV" >/dev/null 2>&1
  rc=$?
  set -e
}
altered() { [[ -f "$T/altered" ]] && cat "$T/altered"; }
# A set array (the governor runs under set -u, which stops at an unset one).
hostile="BASH_VERSINFO[\$(touch $T/marker)]"

# r1: each reading in turn carries a command substitution inside an array subscript.
for which in interval behind current; do
  case $which in
    interval) run 0 420 "$hostile" ;;
    behind) run "$hostile" 420 ;;
    current) run 0 "$hostile" ;;
  esac
  if [[ -e "$T/marker" ]]; then bad "r1 $which reading: its text ran as a command"
  elif [[ $which != interval && -n "$(altered)" ]]; then bad "r1 $which reading: ALTER SYSTEM ran"
  elif [[ $which != interval && $rc != 2 ]]; then bad "r1 $which reading: rc=$rc, want 2"
  else ok "r1 $which reading not a whole number -> not run, no ALTER"; fi
done

# r2
run 0 420 "" 30s 2h
if grep -q "interval '" "$T/queries"; then bad "r2 the governor asked postgres for the length of a setting"
elif [[ "$(altered)" != "ALTER SYSTEM SET archive_timeout = '30s'" ]]; then bad "r2 got '$(altered)'"
else ok "r2 30s and 2h computed from the settings, no query for them"; fi

# r3
run 0 420
if [[ "$(altered)" == "ALTER SYSTEM SET archive_timeout = '1min'" && $rc == 0 ]]; then ok "r3 caught up -> CONNECTED"
else bad "r3 rc=$rc altered='$(altered)'"; fi

# r4
run 9 60
if [[ "$(altered)" == "ALTER SYSTEM SET archive_timeout = '15min'" && $rc == 0 ]]; then ok "r4 behind -> DEGRADED"
else bad "r4 rc=$rc altered='$(altered)'"; fi

# r5
run 0 60
if [[ -z "$(altered)" && $rc == 0 ]]; then ok "r5 already CONNECTED -> no ALTER"
else bad "r5 rc=$rc altered='$(altered)'"; fi

echo "wal-retention-governor readings: $pass passed, $failn failed"
(( failn == 0 ))
