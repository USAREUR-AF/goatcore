#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# ops/ansible/roles/rustfs-cutover/tests/test-rounds-writer.sh
#
# The declared rounds of the writer (ADR 1222, the declarative cutover
# design): the audit writer moves to RustFS, or back to MinIO, by a reviewed
# group_vars commit plus a run of the deploy, through the same task files the
# role itself runs (store-round.yml, store-move.yml, store-unmirror.yml),
# wrapped here in writer-play.yml with a stub writer deploy standing in for
# the real container.
#
# Against the same stand-in host as test-stages.sh (stubs/world.py, the stub
# `docker`/`df`/`du`/`stat` commands in stubs/bin, the stub consumer roles in
# stubs/roles, and the loopback health/metrics/Prometheus endpoints in
# stubs/server.py). The stage play (play.yml) stands in for rounds 2 and 4
# where this file needs them (the readers' move, a tag-driven stage 5). What
# it checks:
#   - no round declared: the writer deploys as before, no record written;
#   - round 1 (the mirror): refuses a store the role does not know and an
#     unscraped mirror; starts with its own baseline and overlap start; a
#     second run changes neither;
#   - round 3 (the handover): refuses while the writer's own settings still
#     name MinIO, without the typed confirmation and with another site's
#     name, changing nothing each time; with the confirmation it runs stages
#     5 to 7 through the cutover's own files and retires the mirror;
#   - round 3 reverted (the return): refuses while a reader is still declared
#     on RustFS, without the acceptance and with another site's name; with
#     the acceptance it reverts rounds 3 and 2 together;
#   - check mode announces the mirror without running it;
#   - a round declared ahead of the readers is refused by the selector guard;
#     a handover interrupted after stage 5 is finished by the next deploy
#     with no confirmation needed;
#   - round 1 reverted (unmirror): refuses while the first writer is not
#     shown stable, then stops the mirror with SIGINT and 70 s and records it
#     under mirrors_stopped; round 1 can start again after;
#   - a mirror the cutover play started (not a declaration) keeps running
#     through a routine writer deploy;
#   - the umbrella order: one run through the writer, the readers' sim roles
#     and the unmirror step moves rounds 1 and then 2, and reverts both
#     together in one commit.
#
# Needs ansible-core, python3 and openssl. Connects to nothing but 127.0.0.1.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROLES="$(cd "$HERE/../.." && pwd)"
ANSIBLE_DIR="$(cd "$ROLES/.." && pwd)"
WORK="$(mktemp -d -t rustfs-cutover-stages-XXXXXX)"
SERVER_PID=""
# KEEP_WORK=1 keeps the work directory (every play log) for reading after a failure.
cleanup() { [ -z "$SERVER_PID" ] || kill "$SERVER_PID" 2>/dev/null || true; if [ -n "${KEEP_WORK:-}" ]; then echo "kept: $WORK" >&2; else rm -rf "$WORK"; fi; }
trap cleanup EXIT
umask 077

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "ok: $*"; }

read -r HEALTH_PORT PROM_PORT M1 M2 < <(python3 -c '
import socket
socks = [socket.socket() for _ in range(4)]
for s in socks: s.bind(("127.0.0.1", 0))
print(" ".join(str(s.getsockname()[1]) for s in socks))')

# A throwaway certificate for the loopback health endpoint; it is its own CA.
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=localhost" \
  -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" \
  -keyout "$WORK/tls.key" -out "$WORK/ca.crt" >/dev/null 2>&1

# The drill record every test host names (synthetic values). The drill gate's
# own refusals are tested on host C, which has a goatnet.
cat > "$WORK/drill-record.json" <<'JSON'
{"drill_goatnet": "low", "goatnet": "low", "date": "2026-12-05", "recovery_time_seconds": 240, "audit_events_lost": 0, "verdict": "pass"}
JSON

export STUB_WORLD=""
export PYTHONDONTWRITEBYTECODE=1   # the stubs leave no cache files in the tree
: > "$WORK/ansible.cfg"
RUSTFS_IMAGE="rustfs/rustfs:1.0.7@sha256:$(printf 'b%.0s' $(seq 64))"
WRITER_IMAGE="registry.example.test/goat-audit-subscriber@sha256:$(printf 'c%.0s' $(seq 64))"
PORTAL_IMAGE="registry.example.test/goat-zenoh-portal@sha256:$(printf 'd%.0s' $(seq 64))"
MINIO_EP="https://minio.fixture.test:9000"
RUSTFS_EP="https://rustfs.fixture.test:9010"

# new_host <name>: a site before the cutover, with its own directories.
new_host() {
  H="$WORK/$1"
  mkdir -p "$H/minio" "$H/rustfs" "$H/second" "$H/evictor" "$H/record"
  : > "$H/evictor/config.json"
  export STUB_WORLD="$H"
  printf '%s\n' "$H" > "$WORK/current-host"
  python3 "$HERE/stubs/world.py" init "$(python3 -c 'import json,sys; print(json.dumps(dict(zip(sys.argv[1::2], sys.argv[2::2]))))' \
    minio_endpoint "$MINIO_EP" rustfs_endpoint "$RUSTFS_EP" rustfs_image "$RUSTFS_IMAGE" writer_image "$WRITER_IMAGE" \
    portal_image "$PORTAL_IMAGE" minio_compose_dir "$H/minio" rustfs_compose_dir "$H/rustfs" minio_data_root "$H/minio-data" \
    second_container audit-subscriber-rustfs second_compose_dir "$H/second" prefix fixture-A)"
  cat > "$H/vars.yml" <<VARS
stub_dir: "$HERE/stubs"
site_id: fixture-site
rustfs_enabled: true
rustfs_tls_enabled: true
rustfs_service_host: rustfs.fixture.test
rustfs_api_port: 9010
rustfs_s3_endpoint: "$RUSTFS_EP"
rustfs_image: "$RUSTFS_IMAGE"
rustfs_audit_bucket_quota_gib: 60
rustfs_telemetry_bucket_quota_gib: 1
rustfs_runtime_detection_bucket_quota_gib: 1
minio_tls_enabled: true
minio_s3_endpoint: "$MINIO_EP"
minio_audit_bucket_quota_gib: 100
minio_telemetry_bucket_quota_gib: 1
minio_runtime_detection_bucket_quota_gib: 1
audit_subscriber_image: "$WRITER_IMAGE"
audit_subscriber_id: fixture-A
portal_image: "$PORTAL_IMAGE"
audit_fifo_evict_dir: "$H/evictor"
audit_fifo_evict_enabled: true
rustfs_cutover_record_dir: "$H/record"
rustfs_cutover_minio_compose_dir: "$H/minio"
rustfs_cutover_minio_data_root: "$H/minio-data"
rustfs_cutover_rustfs_compose_dir: "$H/rustfs"
rustfs_cutover_rustfs_data_root: "$H/rustfs-data"
rustfs_cutover_data_mount: "$H"
rustfs_cutover_health_url: "https://localhost:$HEALTH_PORT/health"
rustfs_cutover_ca_path: "$WORK/ca.crt"
rustfs_cutover_first_writer_metrics_url: "http://127.0.0.1:$M1/metrics"
rustfs_cutover_second_writer_metrics_url: "http://127.0.0.1:$M2/metrics"
rustfs_cutover_second_writer_compose_dir: "$H/second"
rustfs_cutover_prometheus_url: "http://127.0.0.1:$PROM_PORT"
rustfs_cutover_fresh_object_seconds: 8
rustfs_cutover_portal_watch_seconds: 1
rustfs_cutover_overlap_days: 1
rustfs_cutover_drill_record: "$WORK/drill-record.json"
rustfs_cutover_command: "ansible-playbook rustfs-cutover.yml -e target=fixture_hosts"
rustfs_cutover_return_settle_seconds: 2
rustfs_cutover_retire_record_path: "$H/retire/retire.json"
# A site that sets the writer's endpoint and credential names literally, as dev does.
audit_subscriber_s3_endpoint: "$MINIO_EP"
audit_subscriber_s3_secret_key_envvar: FIXTURE_SITE_AUDIT_SUBSCRIBER_S3_SECRET_KEY
# A site that sets the evictor quota from the MinIO quota, as the preprod rung does.
audit_fifo_evict_quota_gib: "{{ minio_audit_bucket_quota_gib }}"
minio_retire_cutover_record_path: "$H/record/cutover.json"
minio_retire_soak_path: "$H/record/soak.jsonl"
minio_retire_record_dir: "$H/retire"
minio_retire_compose_dir: "$H/minio"
minio_retire_data_root: "$H/minio-data"
minio_retire_evictor_dir: "$H/evictor"
minio_retire_health_url: "https://localhost:$HEALTH_PORT/health"
minio_retire_ca_path: "$WORK/ca.crt"
minio_retire_rules_file: "$H/rules/minio.yml"
minio_retire_console_route: "$H/traefik/minio-console.yml"
minio_retire_secret_files: ["$H/minio/.env", "$H/minio/mc-extra-users.env"]
minio_retire_obs_group: ""
goatnet_founder: false
VARS
  mkdir -p "$H/minio-data/audit-integrity" "$H/rules" "$H/traefik"
  echo "an audit object" > "$H/minio-data/audit-integrity/object"
  : > "$H/minio/docker-compose.yml"; echo "MINIO_ROOT_PASSWORD=synthetic" > "$H/minio/.env"; : > "$H/rules/minio.yml"
}

for name in AUDIT_SUBSCRIBER_S3_ACCESS_KEY AUDIT_SUBSCRIBER_S3_SECRET_KEY PORTAL_AUDIT_S3_SECRET_KEY AUDIT_EVICTOR_S3_SECRET_KEY; do
  export "FIXTURE_SITE_${name}=synthetic-minio-${name}" "FIXTURE_SITE_RUSTFS_${name}=synthetic-rustfs-${name}"
done

world() { python3 "$HERE/stubs/world.py" "$@"; }
record() { python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2], {"d": d, "json": json, "len": len, "round": round}))' "$H/record/cutover.json" "$1"; }
calls() { world get calls | python3 -c 'import json,sys; print("\n".join(" ".join(c["argv"]) for c in json.load(sys.stdin)))'; }
N=0
# play <ok|refuse> <label> [ansible-playbook args]: run the role, hold the result to the expectation.
play() {
  local want="$1" label="$2"; shift 2
  N=$((N + 1)); LOG="$WORK/run-$N.log"
  # An empty config: stock settings, with only the repository's filters and the role paths added.
  # UNSET names environment variables this one run must not see.
  local unset=() name
  for name in ${UNSET:-}; do unset+=(-u "$name"); done
  if env ${unset[@]+"${unset[@]}"} PATH="$HERE/stubs/bin:$PATH" ANSIBLE_CONFIG="$WORK/ansible.cfg" REAL_ROLES="$ROLES" ANSIBLE_ROLES_PATH="$HERE/stubs/roles:$ROLES" \
      ANSIBLE_FILTER_PLUGINS="$ANSIBLE_DIR/filter_plugins" ANSIBLE_LOCALHOST_WARNING=false ANSIBLE_INVENTORY_UNPARSED_WARNING=false \
      STUB_SITE_VARS="$H/vars.yml" ansible-playbook -i localhost, "${PLAYFILE:-$HERE/play.yml}" "$@" >"$LOG" 2>&1; then got=ok; else got=refuse; fi
  if [ "$got" != "$want" ]; then tail -40 "$LOG" >&2; fail "$label: expected $want, the play said $got (log above)"; fi
  LAST="$LOG"
}
said() { grep -qF -- "$1" "$LAST" || { tail -30 "$LAST" >&2; fail "the play did not say: $1"; }; }

python3 "$HERE/stubs/server.py" "$WORK/current-host" "$WORK/ca.crt" "$WORK/tls.key" "$HEALTH_PORT" "$PROM_PORT" \
  "$M1=audit-subscriber" "$M2=audit-subscriber-rustfs" >"$WORK/server.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 50); do grep -q ready "$WORK/server.log" 2>/dev/null && break; sleep 0.1; done
grep -q ready "$WORK/server.log" || { cat "$WORK/server.log" >&2; fail "the loopback endpoints did not start"; }

# ---- the declared rounds of the writer ----------------------------------------
WRITER="$(cd "$(dirname "$0")" && pwd)/writer-play.yml"
declare_var() { # declare_var <name> <yaml value>: what a settings commit does
  python3 - "$H/vars.yml" "$1" "$2" <<'PY'
import sys
path, name, value = sys.argv[1:]
lines = [l for l in open(path).read().splitlines() if not l.startswith(name + ":")]
if value != "-":
    lines.append("%s: %s" % (name, value))
open(path, "w").write("\n".join(lines) + "\n")
PY
}
snapshot() { echo "$(cat "$H/record/cutover.json" 2>/dev/null | cksum) $(world get containers | cksum) $(world get stores | cksum)"; }
day_report() {
  python3 -c 'import datetime, json, sys
since = datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ")
print(json.dumps({"since": sys.argv[1], "until": (since + datetime.timedelta(days=1)).strftime("%Y-%m-%dT%H:%M:%SZ"),
                  "status": "PASS", "missing_in_target": 0, "source_events": int(sys.argv[2]), "target_events": int(sys.argv[3])}))' "$@"
}
# age_overlap: move the recorded overlap start 25 hours into the past. It stands
# in for the day an operator waits: stage 3 refuses a comparison window that
# has not ended. Prints the new start.
age_overlap() {
  python3 - "$H/record/cutover.json" <<'PY'
import datetime, json, sys
d = json.load(open(sys.argv[1]))
start = datetime.datetime.strptime(d["stages"]["second-writer"]["overlap_start"], "%Y-%m-%dT%H:%M:%SZ") - datetime.timedelta(hours=25)
d["stages"]["second-writer"]["overlap_start"] = start.strftime("%Y-%m-%dT%H:%M:%SZ")
json.dump(d, open(sys.argv[1], "w"), indent=2, sort_keys=True)
print(d["stages"]["second-writer"]["overlap_start"])
PY
}
put_object() {
  world set "stores.$1.objects" "$(python3 -c 'import json,sys,time
key, age, n = sys.argv[1], float(sys.argv[2]), int(sys.argv[3])
body = "".join(json.dumps({"event_id": "x#%d" % i, "key_expr": "fixture/seq", "ts": "t%d-%s" % (i, key)}) + "\n" for i in range(n))
print(json.dumps({key: {"mtime": time.time() - age, "body": body}}))' "$2" "$3" "$4")"
}
deploys() { world get roles | python3 -c 'import json,sys; print(" ".join("%s:%s" % (x["name"], x["store"]) for x in json.load(sys.stdin) if x["role"] == "audit-subscriber"))'; }

new_host host-r
declare_var object_store_cutover_record_path "\"$H/record/cutover.json\""
PLAYFILE="$WRITER"
play ok "no round declared"
said "Object store round for fixture-site: none"
[ ! -e "$H/record/cutover.json" ] || fail "a deploy with no round wrote the record"
world get containers | grep -q audit-subscriber-rustfs && fail "a deploy with no round started a mirror"
pass "no round: the writer deploys as before"

declare_var audit_subscriber_mirror_store '"minio"'
play refuse "a mirror store the role does not know"
said 'audit_subscriber_mirror_store is "minio"'
declare_var audit_subscriber_mirror_store '"rustfs"'
world set unscraped '"audit-subscriber-rustfs"'
play refuse "round 1, the mirror not scraped"
said "Prometheus is not set to scrape the second writer, so the second writer was NOT started"
said "STOPPED at second-writer for site fixture-site"
world get containers | grep -q audit-subscriber-rustfs && fail "an unscraped mirror was started"
world set unscraped null
play ok "round 1, the mirror"
said "Object store round for fixture-site: mirror"
[ "$(world get containers.audit-subscriber-rustfs.status)" = running ] || fail "the mirror is not running"
[ "$(record 'd["stages"]["second-writer"]["second_writer"]["container"]')" = audit-subscriber-rustfs ] || fail "stage 2 not recorded"
BASE="$(record 'json.dumps(d["stages"]["second-writer"]["first_writer_baseline"], sort_keys=True)')"
grep -q "second-writer	ok" "$H/record/journal.tsv" || fail "the mirror is not in the journal"
play ok "round 1 again"
[ "$(record 'json.dumps(d["stages"]["second-writer"]["first_writer_baseline"], sort_keys=True)')" = "$BASE" ] || fail "a second mirror run moved the baseline"
[ "$(world get containers.audit-subscriber-rustfs.restarts)" = 0 ] || fail "a second mirror run restarted the mirror"
pass "round 1: the mirror starts only when scraped, is recorded as stage 2, and a second run changes nothing"

# Round 2 is the portal and evictor roles' move; the stage play stands in for it here.
day_report "$(age_overlap)" 10 10 > "$WORK/day-r.json"
PLAYFILE="$HERE/play.yml" play ok "round 2 stand-in: stages 3 and 4" --tags overlap,readers -e "{\"rustfs_cutover_compare_reports\": [\"$WORK/day-r.json\"]}"
declare_var portal_audit_object_store '"rustfs"'
declare_var audit_fifo_evict_object_store '"rustfs"'
play ok "round 2 declared, a writer deploy keeps the mirror"
said "Object store round for fixture-site: mirror"

# Round 3, first with the writer settings still naming MinIO.
declare_var audit_subscriber_object_store '"rustfs"'
declare_var audit_subscriber_mirror_store -
S0="$(snapshot)"
play refuse "round 3, the writer settings still name MinIO"
said "do not name the writer the handover starts"
declare_var audit_subscriber_s3_endpoint "\"$RUSTFS_EP\""
declare_var audit_subscriber_s3_access_key_envvar FIXTURE_SITE_RUSTFS_AUDIT_SUBSCRIBER_S3_ACCESS_KEY
declare_var audit_subscriber_s3_secret_key_envvar FIXTURE_SITE_RUSTFS_AUDIT_SUBSCRIBER_S3_SECRET_KEY
D="$(deploys)"
play refuse "round 3 without the typed confirmation"
said "STOPPED at the handover for site fixture-site, before any change"
said "-e audit_subscriber_confirm_store_move=fixture-site"
said "The first writer keeps running on MinIO. Nothing was changed."
said "ROLLBACK: none needed"
said "STATE: "
said "DECISION: "
[ "$(snapshot)" = "$S0" ] || fail "the refused handover changed the record, a container or a store"
[ "$(deploys)" = "$D" ] || fail "the refused handover deployed a writer"
play refuse "round 3 with another site's name" -e audit_subscriber_confirm_store_move=other-site
said 'given: "other-site"'
[ "$(snapshot)" = "$S0" ] || fail "the handover with another site's name changed something"
pass "round 3 refuses, changing nothing, with MinIO writer settings, without the confirmation and with another site's name"

play ok "round 3 with the confirmation" -e audit_subscriber_confirm_store_move=fixture-site
said "Object store round for fixture-site: handover"
[ "$(record 'd["consumers"]["audit_subscriber"]')" = rustfs ] || fail "the handover is not recorded"
[ "$(record '"completed_at" in d["stages"]["record"] and "completed_at" in d["stages"]["consolidate"]')" = True ] || fail "stages 6 and 7 not recorded"
[ "$(record 'd["stages"]["stop-first-writer"]["confirmed_for_site"]')" = fixture-site ] || fail "the confirmation is not recorded"
[ "$(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT) $(world get containers.audit-subscriber.status)" = "$RUSTFS_EP running" ] || fail "the main writer is not on RustFS"
world get containers | grep -q audit-subscriber-rustfs && fail "the mirror was not retired"
for s in preflight stop-first-writer consolidate record; do grep -q "	$s	ok	" "$H/record/journal.tsv" || fail "the journal lacks $s"; done
[ "$(world get ledger | python3 -c 'import json,sys; print(json.load(sys.stdin)[-1]["action"])')" = deploy ] || fail "the ledger row is not promoted"
echo "deploys after the handover: $(deploys | tr ' ' '\n' | tail -3 | tr '\n' ' ')"
pass "round 3 with the confirmation: stages 5, 6 and 7 through the cutover's files, the main writer on RustFS, the mirror retired"

ST="$(calls | grep -c '^stop' || true)"
play ok "round 3 converged, a plain deploy"
said "Object store round for fixture-site: none"
[ "$(calls | grep -c '^stop' || true)" = "$ST" ] || fail "a plain deploy after the handover stopped a writer"
pass "after the handover a plain deploy with the selector rustfs is a normal RustFS deploy"

# Round 3 reverted: the return.
put_object rustfs 2026/12/05/03/after-handover.ndjson 1 4
declare_var audit_subscriber_object_store '"minio"'
declare_var audit_subscriber_mirror_store '"rustfs"'
declare_var audit_subscriber_s3_endpoint "\"$MINIO_EP\""
declare_var audit_subscriber_s3_access_key_envvar -
declare_var audit_subscriber_s3_secret_key_envvar FIXTURE_SITE_AUDIT_SUBSCRIBER_S3_SECRET_KEY
# A return reverts rounds 3 and 2 together: with the portal still declared on
# RustFS it refuses before anything else, even with the acceptance typed.
declare_var audit_fifo_evict_object_store -
S2="$(snapshot)"; D="$(deploys)"; JL="$(wc -l < "$H/record/journal.tsv")"
play refuse "the return with the portal still declared on RustFS" -e audit_subscriber_return_accept_rustfs_only_events=fixture-site
said "STOPPED at the return for site fixture-site, before any change"
said "A return reverts rounds 3 AND 2 together"
said "portal_audit_object_store: rustfs"
said "ROLLBACK: none needed"; said "STATE: "; said "DECISION: "
[ "$(snapshot)" = "$S2" ] || fail "the return with a reader still declared on RustFS changed something"
[ "$(deploys)" = "$D" ] || fail "the return with a reader still declared on RustFS deployed a writer"
[ "$(wc -l < "$H/record/journal.tsv")" = "$JL" ] || fail "the return with a reader still declared on RustFS wrote the journal"
pass "a return while a reader is still declared on RustFS refuses with four lines and changes nothing"
declare_var portal_audit_object_store -
play refuse "the revert of round 3 without the acceptance"
said "STOPPED at the return for site fixture-site, before any change"
said "the writer handed over to RustFS at"
said "--tags return"
said "-e audit_subscriber_return_accept_rustfs_only_events=fixture-site"
[ "$(snapshot)" = "$S2" ] || fail "the refused return changed something"
[ "$(deploys)" = "$D" ] || fail "the refused return deployed a writer"
play refuse "the revert with another site's name" -e audit_subscriber_return_accept_rustfs_only_events=other-site
[ "$(snapshot)" = "$S2" ] || fail "the return with another site's name changed something"
play ok "the revert with the acceptance" -e audit_subscriber_return_accept_rustfs_only_events=fixture-site
said "Object store round for fixture-site: return"
[ "$(record 'd["stages"]') $(record 'd["consumers"]["audit_subscriber"]') $(record 'd["returns"][0]["rustfs_only_events"]')" = "{} minio 4" ] || fail "the return is not recorded: $(record 'json.dumps(d.get("returns"))' | head -c 300)"
[ "$(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT) $(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "$MINIO_EP $MINIO_EP" ] || fail "the site is not on MinIO"
world get containers | grep -q audit-subscriber-rustfs && fail "the same run restarted the mirror after the return"
pass "round 3 reverted: refuses without the acceptance, changing nothing; with it, the cutover's return; the mirror waits for the next run"

play ok "check mode with the mirror declared" --check
said "Check mode: the mirror would run"

# ---- a second host: round 3 declared too early, then a handover interrupted after stage 5
new_host host-s
declare_var object_store_cutover_record_path "\"$H/record/cutover.json\""
declare_var audit_subscriber_mirror_store '"rustfs"'
play ok "host S, round 1"
declare_var audit_subscriber_object_store '"rustfs"'
declare_var audit_subscriber_s3_endpoint "\"$RUSTFS_EP\""
declare_var audit_subscriber_s3_access_key_envvar FIXTURE_SITE_RUSTFS_AUDIT_SUBSCRIBER_S3_ACCESS_KEY
declare_var audit_subscriber_s3_secret_key_envvar FIXTURE_SITE_RUSTFS_AUDIT_SUBSCRIBER_S3_SECRET_KEY
play refuse "host S, round 3 before the readers moved" -e audit_subscriber_confirm_store_move=fixture-site
said "Round 2 comes first"
[ "$(world get containers.audit-subscriber.status)" = running ] || fail "a round skipped ahead stopped the first writer"
pass "a writer declared on RustFS before the readers moved is refused by the selector guard, confirmation or not"
day_report "$(age_overlap)" 10 10 > "$WORK/day-s.json"
PLAYFILE="$HERE/play.yml" play ok "host S, stages 3 to 5 by the stage play" --tags overlap,readers,stop-first-writer -e "{\"rustfs_cutover_compare_reports\": [\"$WORK/day-s.json\"]}" -e rustfs_cutover_confirm_stop_first_writer=fixture-site
[ "$(world get containers.audit-subscriber.status)" = exited ] || fail "stage 5 did not stop the first writer"
play ok "host S, round 3 finishes the handover with no confirmation"
said "Object store round for fixture-site: finish"
[ "$(record '"completed_at" in d["stages"]["record"]') $(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT)" = "True $RUSTFS_EP" ] || fail "the interrupted handover was not finished"
pass "a handover interrupted after stage 5 is finished by the next deploy, which needs no confirmation"

# ---- host U: round 1, then round 1 reverted --------------------------------------
new_host host-u
declare_var object_store_cutover_record_path "\"$H/record/cutover.json\""
declare_var audit_subscriber_mirror_store '"rustfs"'
play ok "host U, round 1"
[ "$(world get containers.audit-subscriber-rustfs.status) $(record 'd["stages"]["second-writer"]["started_by"]')" = "running declaration" ] || fail "round 1 is not recorded as declared"
declare_var audit_subscriber_mirror_store -
world set containers.audit-subscriber.restarts 1
play refuse "round 1 reverted while the first writer restarted"
said "Object store round for fixture-site: unmirror"
said "STOPPED at unmirror for site fixture-site"
said "ROLLBACK: "; said "STATE: "; said "DECISION: "
[ "$(world get containers.audit-subscriber-rustfs.status)" = running ] || fail "a refused unmirror stopped the mirror"
[ "$(record '"second-writer" in d["stages"]')" = True ] || fail "a refused unmirror changed the record"
grep -q "	unmirror	stopped	" "$H/record/journal.tsv" || fail "the refused unmirror is not in the journal"
world set containers.audit-subscriber.restarts 0
pass "round 1 reverted while MinIO is not shown complete: the four-line stop, and the mirror keeps running"
play ok "host U, round 1 reverted"
said "Object store round for fixture-site: unmirror"
world get containers | grep -q audit-subscriber-rustfs && fail "the mirror container is still there"
calls | grep -qx 'stop --signal INT --time 70 audit-subscriber-rustfs' || fail "the mirror was not stopped with SIGINT and 70 s"
[ "$(world get containers.audit-subscriber.status) $(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT)" = "running $MINIO_EP" ] || fail "the unmirror touched the main writer"
[ "$(record '"second-writer" in d["stages"]') $(record 'len(d["mirrors_stopped"])') $(record 'd["mirrors_stopped"][0]["stages"]["second-writer"]["started_by"]')" = "False 1 declaration" ] \
  || fail "the unmirror is not recorded: $(record 'json.dumps(d)' | head -c 400)"
for r in start ok; do grep -q "	unmirror	$r	" "$H/record/journal.tsv" || fail "the journal lacks unmirror $r"; done
S4="$(snapshot)"
play ok "host U, round 1 reverted, again"
said "Object store round for fixture-site: none"
[ "$(snapshot)" = "$S4" ] || fail "a second run after the unmirror changed something"
declare_var audit_subscriber_mirror_store '"rustfs"'
play ok "host U, round 1 declared again"
[ "$(world get containers.audit-subscriber-rustfs.status) $(record '"overlap_start" in d["stages"]["second-writer"]')" = "running True" ] || fail "round 1 declared again did not start a new mirror"
pass "round 1 reverted: the mirror stops after the MinIO checks, its stages move to mirrors_stopped, the journal has it, a second run changes nothing, and round 1 can start again"

# ---- host V: a mirror the cutover play started is not stopped by a routine deploy --
new_host host-v
declare_var object_store_cutover_record_path "\"$H/record/cutover.json\""
PLAYFILE="$HERE/play.yml" play ok "host V, stages 1 and 2 by the stage play" --tags preflight,second-writer
play ok "host V, a routine writer deploy"
said "Object store round for fixture-site: none"
[ "$(world get containers.audit-subscriber-rustfs.status) $(record '"second-writer" in d["stages"]')" = "running True" ] || fail "a routine deploy stopped the play's mirror"
pass "a mirror started by rustfs-cutover.yml --tags second-writer keeps running through a routine writer deploy"

# ---- host W: rounds 2 and 1 reverted in one commit, one umbrella-shaped run --------
# The real play order: the writer, the portal, the evictor, then the short play
# that stops the mirror once the readers are back (object-store.yml).
cat > "$WORK/umbrella.yml" <<EOF2
- import_playbook: $WRITER
- import_playbook: $HERE/reader-round-play.yml
- name: the mirror writer stops once the readers are back
  hosts: localhost
  connection: local
  gather_facts: false
  become: false
  vars_files:
    - "{{ lookup('env', 'STUB_SITE_VARS') }}"
  tasks:
    - name: round 1 reverted, after the readers
      ansible.builtin.include_role:
        name: "{{ lookup('env', 'REAL_ROLES') }}/audit-subscriber"
        tasks_from: store-unmirror.yml
      when: rustfs_enabled | default(false) | bool
EOF2
UMB() { PLAYFILE="$WORK/umbrella.yml" play "$@" -e "{\"sim_roles\": [\"$HERE/stubs/roles/sim-portal\", \"$HERE/stubs/roles/sim-evictor\"]}"; }
new_host host-w
mkdir -p "$H/compare"
declare_var object_store_cutover_record_path "\"$H/record/cutover.json\""
declare_var rustfs_cutover_compare_ledger_path "\"$H/compare/days.jsonl\""
declare_var audit_subscriber_mirror_store '"rustfs"'
UMB ok "host W, round 1 through the umbrella"
[ "$(world get containers.audit-subscriber-rustfs.status)" = running ] || fail "host W: no mirror"
day_report "$(age_overlap)" 100 100 > "$H/compare/days.jsonl"
declare_var portal_audit_object_store '"rustfs"'
declare_var portal_audit_s3_secret_key_envvar FIXTURE_SITE_RUSTFS_PORTAL_AUDIT_S3_SECRET_KEY
declare_var audit_fifo_evict_object_store '"rustfs"'
declare_var audit_fifo_evict_secret_envvar FIXTURE_SITE_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY
UMB ok "host W, round 2 through the umbrella"
[ "$(record 'd["consumers"]["portal_audit"]') $(record 'd["consumers"]["audit_fifo_evict"]') $(record 'd["moved_by"]["portal_audit"]')" = "rustfs rustfs declaration" ] || fail "host W: round 2 not recorded: $(record 'd.get("consumers")')"
for v in portal_audit_object_store portal_audit_s3_secret_key_envvar audit_fifo_evict_object_store audit_fifo_evict_secret_envvar audit_subscriber_mirror_store; do declare_var "$v" -; done
UMB ok "host W, rounds 2 and 1 reverted in one commit"
said "the mirror keeps running. Revert round 2 as well"
world get containers | grep -q audit-subscriber-rustfs && fail "host W: the mirror still runs after the combined revert"
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT) $(world get evictor.store)" = "$MINIO_EP minio" ] || fail "host W: the readers are not back on MinIO"
[ "$(record 'sorted(set(d["consumers"].values()))') $(record '"second-writer" in d["stages"]') $(record 'len(d["mirrors_stopped"])') $(record 'len(d["readers_returned"])')" = "['minio'] False 1 2" ] \
  || fail "host W: record after the combined revert: $(record 'json.dumps(d)' | head -c 400)"
grep -q "	unmirror	ok	" "$H/record/journal.tsv" || fail "host W: the journal lacks the unmirror"
pass "rounds 2 and 1 reverted in one commit: one umbrella run moves the readers back, then stops the mirror"

echo "PASS: rounds-writer ($N play runs)"
