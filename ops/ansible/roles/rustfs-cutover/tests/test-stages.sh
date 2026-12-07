#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# ops/ansible/roles/rustfs-cutover/tests/test-stages.sh
#
# Runs the rustfs-cutover role, stage by stage, against a stand-in host: a JSON
# file that says which containers exist and what each bucket is set to
# (stubs/world.py), stub `docker`, `df`, `du` and `stat` commands that answer
# from it (stubs/bin), stub consumer roles that record the variables they were
# given (stubs/roles), and loopback endpoints for RustFS health over TLS, the
# writers' metrics and Prometheus (stubs/server.py).
#
# It proves the order and the refusals of the play, not the stores: no
# container starts and no object is written. What it checks:
#   - the preflight changes nothing, and refuses two quotas that do not fit and
#     a bucket whose retention differs;
#   - the second writer gets its own state directory (seeded), metrics port and
#     local tail; a second writer in a crash loop FAILS the stage (the earlier
#     play checked the first writer's container and passed); an unscraped
#     second writer fails the stage;
#   - a second run of a stage changes nothing and keeps the first baseline;
#   - the overlap refuses with no comparison, and with an object locked for
#     fewer days;
#   - the readers move only after the overlap, the evictor first in measure-only
#     mode, eviction last; a portal that fails a read fails the stage;
#   - stage 5 refuses without the confirmation and with another site's name,
#     stops the first writer with SIGINT and 70 s, and the rollback then refuses;
#   - the main writer takes over before the second stops; the ledger row is
#     pending from stage 2 and deploy after the record stage;
#   - a full run after completion stops nothing again;
#   - step 3 (minio-retire) refuses while MinIO is declared on, the soak is not
#     clean, locked data is not acknowledged or a container still names MinIO;
#     then it removes MinIO and leaves the data directory;
#   - on a second host, the rollback after stage 4 returns the readers, stops
#     the second writer and clears the stages, and a rung above the lowest
#     refuses without a reason and an operator;
#   - recovery (docs/design/staged-delivery-pattern.md): the drill gate refuses
#     no record, an incomplete record and the drill flag on another goatnet;
#     every stop ends with the rollback for the state reached; the journal has
#     a line per start, end and stop, and `--tags status` prints it and changes
#     nothing; a failed stage 5 handover leaves a record from which stage 5
#     runs again or the return runs; an interrupted stage 5 is finished by the
#     next run; the return refuses while RustFS holds events MinIO lacks,
#     copies them with the acceptance, and refuses after the retirement.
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
  if env ${unset[@]+"${unset[@]}"} PATH="$HERE/stubs/bin:$PATH" ANSIBLE_CONFIG="$WORK/ansible.cfg" ANSIBLE_ROLES_PATH="$HERE/stubs/roles:$ROLES" \
      ANSIBLE_FILTER_PLUGINS="$ANSIBLE_DIR/filter_plugins" ANSIBLE_LOCALHOST_WARNING=false ANSIBLE_INVENTORY_UNPARSED_WARNING=false \
      STUB_SITE_VARS="$H/vars.yml" ansible-playbook -i localhost, "$HERE/${PLAY:-play.yml}" "$@" >"$LOG" 2>&1; then got=ok; else got=refuse; fi
  if [ "$got" != "$want" ]; then tail -40 "$LOG" >&2; fail "$label: expected $want, the play said $got (log above)"; fi
  LAST="$LOG"
}
said() { grep -qF -- "$1" "$LAST" || { tail -30 "$LAST" >&2; fail "the play did not say: $1"; }; }

python3 "$HERE/stubs/server.py" "$WORK/current-host" "$WORK/ca.crt" "$WORK/tls.key" "$HEALTH_PORT" "$PROM_PORT" \
  "$M1=audit-subscriber" "$M2=audit-subscriber-rustfs" >"$WORK/server.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 50); do grep -q ready "$WORK/server.log" 2>/dev/null && break; sleep 0.1; done
grep -q ready "$WORK/server.log" || { cat "$WORK/server.log" >&2; fail "the loopback endpoints did not start"; }

# ---- host A: the whole sequence ------------------------------------------------
new_host host-a

journal() { cut -f2,3 "$H/record/journal.tsv" | tr '\t' ' '; }
play ok "preflight" --tags preflight
[ ! -e "$H/record/cutover.json" ] || fail "the preflight wrote the record"
[ "$(journal | tr '\n' '|')" = "preflight start|preflight ok|" ] || fail "the preflight journal is: $(journal | tr '\n' '|')"
grep -q "drill record $WORK/drill-record.json: goatnet low, 2026-12-05, recovery 240 s, audit events lost 0" "$H/record/journal.tsv" \
  || fail "the journal does not say which drill record let the run start"
[ "$(world get ledger)" = "[]" ] || fail "the preflight wrote a ledger row"
if calls | grep -qE '^(stop|start|compose down)'; then fail "the preflight changed a container"; fi
pass "preflight passes on a healthy site and changes nothing"

world set stores.rustfs.quota_gib '{"audit-integrity": 600, "telemetry-otlp": 1, "runtime-detection-archive": 1}'
play refuse "preflight, quotas that do not fit" --tags preflight -e rustfs_audit_bucket_quota_gib=600
said "under the 15% line"
said "STOPPED at preflight for site fixture-site"
said "ROLLBACK: none needed: no consumer has moved and no second writer runs."
[ "$(journal | tail -1)" = "preflight stopped" ] || fail "the stop is not in the journal"
world set stores.rustfs.quota_gib '{"audit-integrity": 60, "telemetry-otlp": 1, "runtime-detection-archive": 1}'
world set stores.rustfs.retention '"Object locking '"'"'GOVERNANCE'"'"' is configured for 7DAYS."'
play refuse "preflight, a shorter retention on RustFS" --tags preflight
said "target default retention is GOVERNANCE 7 days"
world set stores.rustfs.retention '"Object locking '"'"'GOVERNANCE'"'"' is configured for 30DAYS."'
world set stores.minio.quota_gib '{"audit-integrity": 80, "telemetry-otlp": 1, "runtime-detection-archive": 1}'
play refuse "preflight, a quota the server does not enforce as declared" --tags preflight
said "source enforces a quota of"
world set stores.minio.quota_gib '{"audit-integrity": 100, "telemetry-otlp": 1, "runtime-detection-archive": 1}'
pass "preflight refuses two quotas that do not fit, a shorter retention, and an undeclared quota"

play refuse "overlap before stage 2" --tags overlap
said "no completed second-writer stage"

world set break_writer '"audit-subscriber-rustfs"'
play refuse "second writer in a crash loop" --tags second-writer
said "The second writer (audit-subscriber-rustfs) is restarting"
[ "$(world get containers.audit-subscriber.status)" = running ] || fail "the first writer was touched"
world set break_writer null
pass "a second writer in a crash loop fails stage 2 (the first writer's health does not hide it)"

world set unscraped '"audit-subscriber-rustfs"'
deploys() { world get roles | python3 -c 'import json,sys; print(sum(1 for x in json.load(sys.stdin) if x["role"] == "audit-subscriber"))'; }
D="$(deploys)"
play refuse "second writer not scraped" --tags second-writer
said "Prometheus is not set to scrape the second writer, so the second writer was NOT started"
said 'audit_subscriber_second_writer_target: "audit-subscriber-rustfs:9303"'
[ "$(deploys)" = "$D" ] || fail "a second writer that Prometheus is not set to scrape was deployed"
world set unscraped null
pass "stage 2 checks the scrape target before the second writer starts, and names the setting for both kinds of site"

play ok "second writer" --tags second-writer
given="$(world get roles | python3 -c 'import json,sys; r=[x for x in json.load(sys.stdin) if x["role"]=="audit-subscriber"][-1]; print(r["name"], r["store"], r["state_dir"], r["tail_dir"], r["metrics_port"], r["seed_state_after"])')"
[ "$given" = "audit-subscriber-rustfs rustfs /var/lib/goat-audit-subscriber-rustfs /opt/audit-subscriber-rustfs/tail 9304 0" ] \
  || fail "the second writer was given: $given"
given="$(world get roles | python3 -c 'import json,sys; r=[x for x in json.load(sys.stdin) if x["role"]=="audit-subscriber"][-1]; print(r["s3_endpoint"], r["secret_envvar"], r["apply_lifecycle"])')"
[ "$given" = "$RUSTFS_EP FIXTURE_SITE_RUSTFS_AUDIT_SUBSCRIBER_S3_SECRET_KEY False" ] \
  || fail "the second writer was given the site's literal MinIO endpoint or credential name, or the MinIO lifecycle tasks: $given"
BASE="$(record 'json.dumps(d["stages"]["second-writer"]["first_writer_baseline"], sort_keys=True)')"
[ "$(record 'd["stages"]["second-writer"]["first_writer_baseline"]["counters"]["write_errors"]')" = 2 ] || fail "the baseline lacks the first writer's counters"
START="$(record 'd["stages"]["second-writer"]["overlap_start"]')"
[ "$(world get ledger.0.action) $(world get ledger.0.component)" = "pending rustfs-cutover" ] || fail "stage 2 wrote no pending ledger row"
pass "stage 2: own state directory (seeded with 0), port 9304, own tail; baseline and overlap start recorded; ledger row pending"

STOPS="$(calls | grep -c '^stop' || true)"
play ok "second writer, run again" --tags second-writer
[ "$(record 'json.dumps(d["stages"]["second-writer"]["first_writer_baseline"], sort_keys=True)')" = "$BASE" ] || fail "the second run moved the baseline"
[ "$(record 'd["stages"]["second-writer"]["overlap_start"]')" = "$START" ] || fail "the second run moved the overlap start"
[ "$(world get containers.audit-subscriber-rustfs.restarts)" = 0 ] || fail "the second run restarted the second writer"
pass "stage 2 run twice: same baseline, same overlap start, nothing restarted"

play refuse "readers before the overlap" --tags readers
said "no completed overlap stage"
play refuse "overlap with no comparison" --tags overlap
said "0 clean day(s) of 1"
said "ROLLBACK: ansible-playbook rustfs-cutover.yml -e target=fixture_hosts --tags rollback"
# Status: the journal and the state, and nothing changes.
before="$(cat "$H/record/journal.tsv" "$H/record/cutover.json" | cksum) $(world get calls | python3 -c 'import json,sys; print(sum(1 for c in json.load(sys.stdin) if c["argv"][0] in ("stop", "start") or c["argv"][:2] == ["compose", "down"]))') $(world get roles | cksum)"
play ok "status" --tags status
said "JOURNAL $H/record/journal.tsv"
said "overlap            stopped"
said "position: overlap"
said "ROLLBACK from here: ansible-playbook rustfs-cutover.yml -e target=fixture_hosts --tags rollback"
after="$(cat "$H/record/journal.tsv" "$H/record/cutover.json" | cksum) $(world get calls | python3 -c 'import json,sys; print(sum(1 for c in json.load(sys.stdin) if c["argv"][0] in ("stop", "start") or c["argv"][:2] == ["compose", "down"]))') $(world get roles | cksum)"
[ "$before" = "$after" ] || fail "--tags status changed the journal, the record, a container or a consumer"
pass "status prints the journal and the state, names the rollback, and changes nothing"
# One clean day that starts at the recorded overlap start. The day is not over
# yet, so the stage refuses it (lab run of 2026-12-05: it passed before).
day_report() { # day_report <since> <source events> <target events>
  python3 -c 'import datetime, json, sys
since = datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ")
print(json.dumps({"since": sys.argv[1], "until": (since + datetime.timedelta(days=1)).strftime("%Y-%m-%dT%H:%M:%SZ"),
                  "status": "PASS", "missing_in_target": 0, "source_events": int(sys.argv[2]), "target_events": int(sys.argv[3])}))' "$@"
}
day_report "$START" 5000 5000 > "$WORK/day-not-over.json"
play refuse "overlap, a compared day that has not ended" --tags overlap -e "{\"rustfs_cutover_compare_reports\": [\"$WORK/day-not-over.json\"]}"
said "ends after the current time"
START="$(age_overlap)"
python3 - "$START" > "$WORK/day1.json" <<'PY'
import datetime, json, sys
since = datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ")
until = since + datetime.timedelta(days=1)
print(json.dumps({"since": since.strftime("%Y-%m-%dT%H:%M:%SZ"), "until": until.strftime("%Y-%m-%dT%H:%M:%SZ"),
                  "status": "PASS", "missing_in_target": 0, "source_events": 5000, "target_events": 5000}))
PY
REPORTS=(-e "{\"rustfs_cutover_compare_reports\": [\"$WORK/day1.json\"]}")
world set stores.rustfs.object_lock_days 7
play refuse "overlap, an object locked for 7 days" --tags overlap "${REPORTS[@]}"
said "expected 30 days"
world set stores.rustfs.object_lock_days 30
sed 's/"target_events": 5000/"target_events": 4999/' "$WORK/day1.json" > "$WORK/short.json"
play refuse "overlap, a PASS with fewer target events" --tags overlap -e "{\"rustfs_cutover_compare_reports\": [\"$WORK/short.json\"]}"
said "counts 4999 target events against 5000 source events"
world set containers.audit-subscriber.metrics '{"uploaded": 130, "write_errors": 3, "drops": 0}'
play refuse "overlap, the first writer failed a write" --tags overlap "${REPORTS[@]}"
said "A writer failed a write"
world set containers.audit-subscriber.metrics '{"uploaded": 130, "write_errors": 2, "drops": 0}'
play ok "overlap" --tags overlap "${REPORTS[@]}"
[ "$(record 'round(d["stages"]["overlap"]["retention_gate"]["locked_days"], 2)')" = 30.0 ] || fail "the retention gate result is not recorded"
pass "stage 3: refuses no comparison, a 7 day lock, a short target count and a writer error; passes when all three hold"

world set break_portal true
play refuse "readers, a portal that fails a read" --tags readers
said "The portal audit reader is not reading"
world set break_portal null
world set containers.goat-zenoh-portal.log '""'
play ok "readers" --tags readers
order="$(world get roles | python3 -c 'import json,sys; print(" ".join("%s:%s:%s" % (x["role"], x.get("store"), x.get("enabled", "")) for x in json.load(sys.stdin) if x["role"] != "audit-subscriber" and x["role"] != "rollback-ledger")[-200:])')"
case "$order" in *"audit-fifo-evict:rustfs:False goat-zenoh-portal:rustfs: audit-fifo-evict:rustfs:True") ;; *) fail "reader order was: $order" ;; esac
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "$RUSTFS_EP" ] || fail "the portal does not read RustFS"
[ "$(record 'd["consumers"]["portal_audit"]')" = rustfs ] || fail "the record does not say the portal reads RustFS"
pass "stage 4: evictor measure-only, then the portal (checked in its running environment), then eviction"

play refuse "stage 5 without the confirmation" --tags stop-first-writer
said "STAGE 5 IS THE POINT OF NO RETURN"
said "Refused: stage 5 is the point of no return and needs -e rustfs_cutover_confirm_stop_first_writer=fixture-site"
play refuse "stage 5 with another site's name" --tags stop-first-writer -e rustfs_cutover_confirm_stop_first_writer=other-site
[ "$(world get containers.audit-subscriber.status)" = running ] || fail "the first writer stopped without the confirmation"
play refuse "a full run stops at stage 5 without the confirmation" "${REPORTS[@]}"
[ "$(world get containers.audit-subscriber.status)" = running ] || fail "a full run stopped the first writer without the confirmation"
play ok "stage 5" --tags stop-first-writer -e rustfs_cutover_confirm_stop_first_writer=fixture-site
calls | grep -qx 'stop --signal INT --time 70 audit-subscriber' || fail "the first writer was not stopped with SIGINT and 70 s"
[ "$(world get containers.audit-subscriber.status)" = exited ] || fail "the first writer is not stopped"
[ "$(world get containers.audit-subscriber-rustfs.status)" = running ] || fail "the second writer is not running"
[ "$(record 'd["consumers"]["audit_subscriber"]')" = rustfs ] || fail "the handover is not recorded"
pass "stage 5: refuses without the site's name; stops the first writer with SIGINT and 70 s; handover recorded"

play refuse "rollback after stage 5" --tags rollback
said "this rollback covers stages 2 to 4 only"
said "ROLLBACK: The point of no return is passed: no rollback by configuration exists. Return to MinIO: ansible-playbook rustfs-cutover.yml -e target=fixture_hosts --tags return"
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "$RUSTFS_EP" ] || fail "the refused rollback moved the portal"
pass "the rollback refuses after stage 5 and changes nothing"

play refuse "record before stage 6" --tags record
play ok "stage 6" --tags consolidate
[ "$(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT)" = "$RUSTFS_EP" ] || fail "the main writer does not store to RustFS"
[ "$(world get containers.audit-subscriber.status)" = running ] || fail "the main writer is not running"
world get containers | grep -q audit-subscriber-rustfs && fail "the second writer's container is still there"
last2="$(calls | grep -E '^(stop|compose down)' | tail -2 | tr '\n' '|')"
[ "$last2" = "stop --signal INT --time 70 audit-subscriber-rustfs|compose down|" ] || fail "the second writer was not stopped last: $last2"
pass "stage 6: the main writer stores to RustFS before the second writer stops with SIGINT and 70 s"

play ok "stage 7" --tags record
[ "$(world get ledger | python3 -c 'import json,sys; print(json.load(sys.stdin)[-1]["action"])')" = deploy ] || fail "the ledger row is not promoted"
[ "$(record 'len(d["to_commit"])')" = 8 ] || fail "the record does not list the eight lines to commit (three selectors, four credential names, the lifecycle switch)"
[ "$(record 'd["literals_to_change"][0][:28]')" = "audit_subscriber_s3_endpoint" ] || fail "the record does not name the site's literal MinIO endpoint"
[ "$(record 'len([x for x in d["literals_to_change"] if x.startswith("audit_fifo_evict_quota_gib (it names the MinIO value; remove it, or set it to 60)")])')" = 1 ] \
  || fail "the record does not name the evictor quota that the site sets from the MinIO quota"
said "Also change in group_vars: audit_subscriber_s3_endpoint"
[ "$(record 'd["stages"]["record"]["measured"]["disk_budget"]["ok"]')" = True ] || fail "the record lacks the measured disk budget"
pass "stage 7: ledger row promoted to deploy; measured values, the lines to commit and the site's literal MinIO endpoint are recorded"

STOPS="$(calls | grep -c '^stop' || true)"
play ok "the whole play again, after completion" "${REPORTS[@]}"
[ "$(calls | grep -c '^stop' || true)" = "$STOPS" ] || fail "a run after completion stopped a writer"
[ "$(world get containers.audit-subscriber.status)" = running ] || fail "a run after completion changed the main writer"
pass "the whole play run again after completion stops nothing and passes"

play ok "soak, a clean day" --tags soak
[ "$(python3 -c 'import json,sys; print(json.loads(open(sys.argv[1]).read().splitlines()[-1])["clean"])' "$H/record/soak.jsonl")" = True ] || fail "the soak row is not clean"
world set containers.audit-subscriber.metrics '{"uploaded": 9, "write_errors": 1, "drops": 0}'
play refuse "soak, a write error" --tags soak
said "write errors rose from 0 to 1"
[ "$(wc -l < "$H/record/soak.jsonl" | tr -d ' ')" = 2 ] || fail "the failed soak day wrote no row"
pass "soak: a clean day writes a clean row; a write error writes a failed row and fails the run"

# ---- host A, step 3: retire MinIO ------------------------------------------------
PLAY=play-retire.yml
END=(-e minio_enabled=false -e audit_subscriber_object_store=rustfs -e portal_audit_object_store=rustfs -e audit_fifo_evict_object_store=rustfs)
printf 'MC_HOST_evictor=https://goat-audit-evictor:synthetic@rustfs.fixture.test:9010\n' > "$H/evictor/evictor.env"
play refuse "retire, no drill record" "${END[@]}" -e "rustfs_cutover_drill_record=$WORK/no-such-record.json"
said "Drill gate: no drill record at $WORK/no-such-record.json"
said "Nothing was stopped or removed: MinIO is as it was."
# Round 4: the site has not declared minio_enabled: false at all. The umbrella
# play imports minio-retire.yml on every converge, so this must be a quiet
# no-op, not a refusal: no gate runs, nothing on the host changes.
play ok "retire, round 4 is a no-op while the site still declares MinIO on"
said "round 4 is a no-op on fixture-site"
said "minio_enabled is unset, which defaults to true, not false"
[ "$(world get containers.minio.status)" = running ] || fail "a round 4 no-op touched MinIO"
calls | tail -1 | grep -qE '^inspect .* minio$' || fail "a round 4 no-op ran more than the two facts reads"
# minio_enabled: false, but the site has not finished declaring the end state
# (a consumer selector still names minio): round 4 is past its entry check, so
# the gate below still refuses, as it always has.
play refuse "retire, minio_enabled false but a consumer still names minio" -e minio_enabled=false
said "must declare the end state before MinIO is retired"
said "STOPPED at retire-gates for site fixture-site"
play refuse "retire, two soak rows of which one failed" "${END[@]}"
said "does not show 7 clean days in a row"
# Seven clean days up to today.
python3 - "$H/record/soak.jsonl" <<'PY'
import datetime, json, sys
today = datetime.datetime.now(datetime.timezone.utc).date()
with open(sys.argv[1], "w") as fh:
    for back in range(6, -1, -1):
        fh.write(json.dumps({"day": (today - datetime.timedelta(days=back)).isoformat(), "clean": True, "problems": []}) + "\n")
PY
python3 - "$H/record/cutover.json" <<'PY'
import datetime, json, sys
d = json.load(open(sys.argv[1]))
d["stages"]["stop-first-writer"]["completed_at"] = (datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=8)).strftime("%Y-%m-%dT%H:%M:%SZ")
json.dump(d, open(sys.argv[1], "w"))
PY
world set stores.minio.find_newer '"fixture-A/new.ndjson"'
play refuse "retire, MinIO still holds objects inside their lock period" "${END[@]}"
said "still holds objects inside their lock period"
play refuse "retire, the acknowledgement names another site" "${END[@]}" -e minio_retire_ack_locked_data=other-site
world set stores.minio.find_newer '""'
world set containers.panoscope "$(world get containers.goat-zenoh-portal | python3 -c 'import json,sys; c=json.load(sys.stdin); c["env"]={"PANOSCOPE_MINIO_ENDPOINT": "minio.fixture.test:9000"}; print(json.dumps(c))')"
play refuse "retire, another container still names the MinIO endpoint" "${END[@]}"
said "Containers whose environment names the MinIO endpoint: panoscope (PANOSCOPE_MINIO_ENDPOINT)"
said "Find the setting of that service that renders each variable"
if grep -q "minio.fixture.test:9000" <(grep "panoscope (" "$LAST"); then fail "the refusal printed a value of a container environment"; fi
[ "$(world get containers.minio.status)" = running ] || fail "a refused retirement stopped MinIO"
[ -s "$H/minio/.env" ] || fail "a refused retirement removed a file"
world set containers.panoscope.status '"exited"'
world set minio_scrape_jobs true
play refuse "retire, Prometheus on this host still scrapes the MinIO jobs" "${END[@]}"
said "still scrapes the job(s) minio, minio-bucket"
said "Run the monitoring play for this site"
world set minio_scrape_jobs null
pass "step 3 refuses: MinIO still declared on, an unclean soak, locked data without the site's name, a container still on MinIO"

# At the founding site the retirement also removes the console's sign-in client,
# a Hydra client write that runs only at the hub (roles/ory/tasks/hub-only.yml).
# The hub read comes before any change, so a site that cannot show it is the hub
# refuses with MinIO untouched.
FOUNDER=(-e goatnet_founder=true -e "minio_retire_hydra_admin=http://127.0.0.1:$PROM_PORT")
world set hydra_clients '["minio"]'
play refuse "retire at the founding site, the hub record cannot be read" "${END[@]}" "${FOUNDER[@]}"
said "GB-564: minio-retire refused"
said "Nothing was stopped or removed: MinIO is as it was."
[ "$(world get containers.minio.status)" = running ] || fail "a retirement refused at the hub gate stopped MinIO"
[ -s "$H/minio/.env" ] || fail "a retirement refused at the hub gate removed a file"
world get hydra_clients | grep -q '"minio"' || fail "a retirement refused at the hub gate removed the sign-in client"
world set containers.postgres-a '{"image": "postgres", "status": "running", "health": "none", "restarts": 0, "started_at": "2026-12-01T00:00:00.000000Z", "exit_code": 0, "env": {}, "mounts": [], "log": "", "metrics": null}'
pass "retire at the founding site refuses before any change when the hub record cannot be read"

play ok "retire" "${END[@]}" "${FOUNDER[@]}"
world get hydra_clients | grep -q '"minio"' && fail "the founding site's retirement left the sign-in client"
world get containers | grep -q '"minio"' && fail "MinIO is still there"
[ "$(cat "$H/minio-data/audit-integrity/object")" = "an audit object" ] || fail "THE DATA DIRECTORY WAS TOUCHED"
[ ! -e "$H/minio/.env" ] && [ ! -e "$H/rules/minio.yml" ] || fail "a credential file or the rules file was left"
[ "$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["data_directory_deleted"], d["soak_clean_days"])' "$H/retire/retire.json")" = "False 7" ] || fail "the retirement record is wrong"
[ "$(world get ledger | python3 -c 'import json,sys; r=json.load(sys.stdin)[-1]; print(r["action"], r["component"])')" = "deploy minio-retire" ] || fail "no minio-retire ledger row"
# The site's pin table renders no minio_image: the ref names the image the container ran.
[ "$(world get ledger | python3 -c 'import json,sys; print(json.load(sys.stdin)[-1]["ref"])')" = "minio-retire/1@registry.example.test/minio@sha256:$(printf 'a%.0s' $(seq 64))" ] \
  || fail "the retirement's ledger ref does not name the image of the running MinIO: $(world get ledger | python3 -c 'import json,sys; print(json.load(sys.stdin)[-1]["ref"])')"
said "DATA LEFT IN PLACE"
play ok "retire, run again" "${END[@]}" "${FOUNDER[@]}"
[ "$(world get ledger | python3 -c 'import json,sys; print(len({r["ref"] for r in json.load(sys.stdin) if r["component"] == "minio-retire"}))')" = 1 ] \
  || fail "a second retirement run wrote another ref (the container is gone, the ref comes from the record)"
[ "$(cat "$H/minio-data/audit-integrity/object")" = "an audit object" ] || fail "the second retirement run touched the data directory"
pass "step 3: MinIO stopped and removed, rules and credential files removed, data directory left, ledger row written; safe to run twice"
PLAY=play.yml
grep -q "retire	ok" "$H/record/journal.tsv" || fail "the retirement is not in the journal"
play refuse "return after the retirement" --tags return -e rustfs_cutover_return_accept_rustfs_only_events=fixture-site
said "MinIO is retired on this host"
said "ROLLBACK: none: MinIO is retired at this site"
play ok "status after the retirement" --tags status
said "MinIO is RETIRED on this host"
pass "after the retirement the return refuses, and every stop says that no rollback exists"

# ---- host P: a site born without MinIO -----------------------------------------
# facts.yml computes retire_record_complete and retire_minio_present before any
# check of minio_enabled. A site with neither a cutover record nor a MinIO
# container (minio-retire has never had anything to do here) must still end ok
# with the "no cutover record" wording, not the "no MinIO container" wording
# that a site that already finished retiring would get.
new_host host-p
world del containers.minio
PLAY=play-retire.yml
play ok "retire, a site born without MinIO" "${END[@]}"
said "round 4 is a quiet skip on fixture-site"
said "no cutover record on this host shows a finished cutover for this site (a site born without MinIO, or the cutover has not reached here yet)"
grep -qF "no MinIO container exists on this host (already retired)" "$LAST" \
  && fail "a site born without MinIO got the already-retired wording instead of the no-record wording"
calls | tail -1 | grep -qE '^inspect .* minio$' || fail "a site born without MinIO ran more than the two facts reads"
PLAY=play.yml
pass "a site born without MinIO: round 4 ends ok with the no-cutover-record wording, and nothing past the facts reads ran"

# ---- host B: rollback after stage 4, and the rung rule -------------------------
new_host host-b
play ok "host B, stages 1 and 2" --tags preflight,second-writer
python3 - "$(age_overlap)" > "$WORK/day-b.json" <<'PY'
import datetime, json, sys
since = datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ")
print(json.dumps({"since": sys.argv[1], "until": (since + datetime.timedelta(days=1)).strftime("%Y-%m-%dT%H:%M:%SZ"),
                  "status": "PASS", "missing_in_target": 0, "source_events": 10, "target_events": 10}))
PY
play ok "host B, stages 3 and 4" --tags overlap,readers -e "{\"rustfs_cutover_compare_reports\": [\"$WORK/day-b.json\"]}"
play ok "host B, rollback" --tags rollback
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "$MINIO_EP" ] || fail "the rollback did not return the portal to MinIO"
[ "$(world get evictor.store) $(world get evictor.enabled)" = "minio True" ] || fail "the rollback did not return the evictor to MinIO as declared"
world get containers | grep -q audit-subscriber-rustfs && fail "the rollback left the second writer"
calls | grep -qx 'stop --signal INT --time 70 audit-subscriber-rustfs' || fail "the rollback did not stop the second writer with SIGINT and 70 s"
[ "$(world get containers.audit-subscriber.status) $(world get containers.audit-subscriber.restarts)" = "running 0" ] || fail "the rollback touched the first writer"
[ "$(record 'd["stages"]') $(record 'd["consumers"]["portal_audit"]') $(record 'len(d["rollbacks"])')" = "{} minio 1" ] || fail "the rollback is not recorded"
play ok "host B, rollback again" --tags rollback
play ok "host B, stage 2 after a rollback" --tags second-writer
pass "rollback after stage 4: readers on MinIO, second writer stopped, first writer untouched, stages cleared; safe to run twice; stage 2 starts again"

# A synthetic checkout whose ladder puts this site's goatnet above another rung.
R="$WORK/repo"; mkdir -p "$R/ops/release" "$R/ops/pins" "$R/ops/ansible/group_vars/low_hosts" "$R/ops/ansible/group_vars/high_hosts"
cp "$ANSIBLE_DIR/../release/ladder_gate.py" "$R/ops/release/"
printf 'rungs:\n  - {name: dev, goatnet: low, status: live}\n  - {name: prod, goatnet: high, status: live}\nhops: []\n' > "$R/ops/release/ladder.yaml"
printf 'goatnets:\n  low: {members: [low_hosts], opt_in: [rustfs]}\n  high: {members: [high_hosts], opt_in: [rustfs]}\ncomponents:\n  rustfs: {var: rustfs_image, opt_in: true, deploy_playbook: rustfs-bootstrap.yml, fleet: "%s"}\n' "$RUSTFS_IMAGE" > "$R/ops/pins/fleet-pins.yaml"
for g in low_hosts high_hosts; do printf 'rustfs_image: "%s"\n' "$RUSTFS_IMAGE" > "$R/ops/ansible/group_vars/$g/pins.yml"; done
new_host host-c
RUNG=(-e "rustfs_cutover_repo_root=$R")
play ok "the lowest rung needs no statement" --tags preflight "${RUNG[@]}" -e rustfs_cutover_goatnet=low
play refuse "a rung above the lowest, no statement" --tags preflight "${RUNG[@]}" -e rustfs_cutover_goatnet=high
said "GB-373 ladder"
play refuse "a rung above the lowest, a reason and no operator" --tags preflight "${RUNG[@]}" -e rustfs_cutover_goatnet=high -e "rustfs_cutover_skip_rung_reason='dev finished'"
play ok "a rung above the lowest, a reason and an operator" --tags preflight "${RUNG[@]}" -e rustfs_cutover_goatnet=high \
  -e "rustfs_cutover_skip_rung_reason='dev cutover and soak confirmed, log entry 12'" -e rustfs_cutover_skip_rung_ack=operator-one
play ok "the rollback is never held by the rung rule" --tags rollback "${RUNG[@]}" -e rustfs_cutover_goatnet=high
pass "rung rule: the lowest rung passes; a rung above refuses without both a reason and an operator; the rollback is not held"

# ---- host C: the drill gate ------------------------------------------------------
LOW=("${RUNG[@]}" -e rustfs_cutover_goatnet=low)
play refuse "no drill record" --tags preflight "${LOW[@]}" -e "rustfs_cutover_drill_record=$WORK/no-such-record.json"
said "Drill gate: no drill record at $WORK/no-such-record.json; the drill on a development goatnet comes first"
said "ROLLBACK: none needed"
echo '{"drill_goatnet": "low", "goatnet": "low", "date": "2026-12-05", "verdict": "pass"}' > "$WORK/drill-incomplete.json"
play refuse "an incomplete drill record" --tags preflight "${LOW[@]}" -e "rustfs_cutover_drill_record=$WORK/drill-incomplete.json"
said "is incomplete: missing or invalid recovery_time_seconds, audit_events_lost"
sed 's/"verdict": "pass"/"verdict": "fail"/' "$WORK/drill-record.json" > "$WORK/drill-failed.json"
play refuse "a drill record with the verdict fail" --tags preflight "${LOW[@]}" -e "rustfs_cutover_drill_record=$WORK/drill-failed.json"
said "has the verdict 'fail', not 'pass'"
echo '{"drill_goatnet": "low"}' > "$WORK/drill-named.json"
play refuse "the drill flag on a goatnet that is not the drill goatnet" --tags preflight "${RUNG[@]}" -e rustfs_cutover_goatnet=high \
  -e "rustfs_cutover_skip_rung_reason='dev finished, log entry 12'" -e rustfs_cutover_skip_rung_ack=operator-one \
  -e rustfs_cutover_drill=true -e "rustfs_cutover_drill_record=$WORK/drill-named.json"
said "the drill flag runs only on the drill goatnet ('low'); this run is for goatnet 'high'"
play refuse "a record that only names the drill goatnet, without the drill flag" --tags second-writer "${LOW[@]}" -e "rustfs_cutover_drill_record=$WORK/drill-named.json"
[ "$(world get ledger)" = "[]" ] || fail "a stage refused by the drill gate wrote a ledger row"
world get containers | grep -q audit-subscriber-rustfs && fail "a stage refused by the drill gate started the second writer"
play ok "the drill itself, on the drill goatnet" --tags preflight "${LOW[@]}" -e rustfs_cutover_drill=true -e "rustfs_cutover_drill_record=$WORK/drill-named.json"
grep -q "this run is the drill on goatnet low" "$H/record/journal.tsv" || fail "the journal does not say that the run was the drill"
play ok "a complete drill record" --tags preflight "${LOW[@]}"
pass "drill gate: refuses no record, an incomplete record, a failed drill and the drill flag on another goatnet; passes the drill itself and a complete record"

# through_stage4 <name>: a new host taken through stages 1 to 4.
through_stage4() {
  new_host "$1"
  play ok "$1, stages 1 and 2" --tags preflight,second-writer
  day_report "$(age_overlap)" 10 10 > "$WORK/day-$1.json"
  play ok "$1, stages 3 and 4" --tags overlap,readers -e "{\"rustfs_cutover_compare_reports\": [\"$WORK/day-$1.json\"]}"
}
CONFIRM=(-e rustfs_cutover_confirm_stop_first_writer=fixture-site)
ACCEPT=(-e rustfs_cutover_return_accept_rustfs_only_events=fixture-site)
stops() { calls | grep -c '^stop' || true; }
# put_object <store> <key> <age in seconds> <events>: an audit object a test puts in a store.
put_object() {
  world set "stores.$1.objects" "$(python3 -c 'import json,sys,time
key, age, n = sys.argv[1], float(sys.argv[2]), int(sys.argv[3])
body = "".join(json.dumps({"event_id": "x#%d" % i, "key_expr": "fixture/seq", "ts": "t%d-%s" % (i, key)}) + "\n" for i in range(n))
print(json.dumps({key: {"mtime": time.time() - age, "body": body}}))' "$2" "$3" "$4")"
}

# ---- host D: a stage 5 handover that fails, then a second attempt -------------------
through_stage4 host-d
world set freeze_on_stop '"rustfs"'     # from the stop on, the second writer stores nothing new
play refuse "stage 5, the second writer stores nothing after the stop" --tags stop-first-writer "${CONFIRM[@]}"
said "the first writer was STARTED AGAIN"
said "The point of no return is NOT passed"
said "ROLLBACK: The first writer was stopped, or its stop began, so MinIO may lack events. Return to MinIO: ansible-playbook rustfs-cutover.yml -e target=fixture_hosts --tags return"
[ "$(world get containers.audit-subscriber.status)" = running ] || fail "the first writer was not started again"
[ "$(record '"stop-first-writer" in d["stages"]') $(record 'len(d["failed_handovers"])') $(record 'len(d["minio_gaps"])')" = "False 1 1" ] \
  || fail "the failed handover is not recorded as an attempt with the time MinIO had no writer"
[ "$(record 'd["stages"]["second-writer"]["first_writer_baseline"]["started_at"] == d["failed_handovers"][0]["first_writer_after"]["started_at"]')" = True ] \
  || fail "the first writer's baseline is not its state after the restart"
world set freeze null
play refuse "rollback after a failed handover" --tags rollback
said "MinIO had no writer for a time"
put_object minio 2026/12/05/01/minio-only.ndjson 20 2
play refuse "stage 5 again, RustFS missed events since the failed attempt" --tags stop-first-writer "${CONFIRM[@]}"
said "MinIO holds 2 audit event(s) that RustFS lacks"
[ "$(world get containers.audit-subscriber.status)" = running ] || fail "the refused second attempt stopped the first writer"
world set stores.minio.objects '{}'
play ok "stage 5 again, RustFS holds every event" --tags stop-first-writer "${CONFIRM[@]}"
[ "$(record 'd["consumers"]["audit_subscriber"]') $(record '"completed_at" in d["stages"]["stop-first-writer"]') $(record '"failed_at" in d["stages"]["stop-first-writer"]')" = "rustfs True False" ] \
  || fail "the second attempt is not recorded as a clean handover"
pass "a failed stage 5 handover: first writer back, attempt and gap recorded, no hand edit; the second attempt compares the stores, then passes"

# ---- host E: a failed handover, then the return ---------------------------------------
through_stage4 host-e
world set freeze_on_stop '"rustfs"'
play refuse "host E, stage 5 fails" --tags stop-first-writer "${CONFIRM[@]}"
world set freeze null
play ok "host E, the return after a failed handover" --tags return
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "$MINIO_EP" ] || fail "the return did not move the portal to MinIO"
[ "$(world get evictor.store)" = minio ] || fail "the return did not move the evictor to MinIO"
world get containers | grep -q audit-subscriber-rustfs && fail "the return left the second writer"
[ "$(record 'd["stages"]') $(record 'len(d["returns"])') $(record 'd["returns"][0]["rustfs_only_events"]') $(record '"minio_gaps" in d')" = "{} 1 0 False" ] || fail "the return is not recorded"
play ok "host E, stage 2 after the return" --tags second-writer
pass "after a failed handover the return needs no acceptance when RustFS holds nothing MinIO lacks; a new cutover starts at stage 2"

# ---- host F: the return after stage 5 --------------------------------------------------
through_stage4 host-f
play ok "host F, stage 5" --tags stop-first-writer "${CONFIRM[@]}"
put_object rustfs 2026/12/05/02/only-on-rustfs.ndjson 1 3
S="$(stops)"
play refuse "the return, RustFS holds events MinIO lacks" --tags return
said "RustFS holds 3 audit event(s) that MinIO lacks, in 1 object(s)"
said "-e rustfs_cutover_return_accept_rustfs_only_events=fixture-site"
[ "$(stops) $(world get containers.audit-subscriber.status) $(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "$S exited $RUSTFS_EP" ] \
  || fail "the refused return changed a writer or a reader"
[ "$(world get stores.minio | python3 -c 'import json,sys; print(len(json.load(sys.stdin).get("objects", {})))')" = 0 ] || fail "the refused return copied an object"
play refuse "the return, the acceptance names another site" --tags return -e rustfs_cutover_return_accept_rustfs_only_events=other-site
play ok "the return, the count accepted" --tags return "${ACCEPT[@]}"
[ "$(world get stores.minio.objects | python3 -c 'import json,sys; print(sorted(json.load(sys.stdin)))')" = "['2026/12/05/02/only-on-rustfs.ndjson']" ] \
  || fail "the object that held the events is not on MinIO"
[ "$(world get stores.rustfs.objects | python3 -c 'import json,sys; print(len(json.load(sys.stdin)))')" = 1 ] || fail "the return removed an object from RustFS"
[ "$(wc -l < "$H/record/return-copied.tsv" | tr -d ' ')" = 1 ] || fail "the list of copied objects is not written"
[ "$(world get containers.audit-subscriber.status) $(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT)" = "running $MINIO_EP" ] || fail "the main writer does not store to MinIO"
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT) $(world get evictor.store)" = "$MINIO_EP minio" ] || fail "the readers are not on MinIO"
world get containers | grep -q audit-subscriber-rustfs && fail "the return left the second writer"
given="$(world get roles | python3 -c 'import json,sys; r=[x for x in json.load(sys.stdin) if x["role"]=="audit-subscriber"][-1]; print(r["name"], r["store"], r["s3_endpoint"], r["secret_envvar"], r["apply_lifecycle"])')"
[ "$given" = "audit-subscriber minio $MINIO_EP FIXTURE_SITE_AUDIT_SUBSCRIBER_S3_SECRET_KEY False" ] || fail "the main writer was given: $given"
[ "$(record 'd["stages"]') $(record 'd["returns"][0]["rustfs_only_events"]') $(record 'd["returns"][0]["recoverable_copy"]["first_copy"]["verified_objects"]') $(record 'd["consumers"]["audit_subscriber"]')" = "{} 3 1 minio" ] \
  || fail "the return is not recorded with its count and its copy"
if calls | grep -qE '(^| )(rm|rb)( |$)'; then fail "the return deleted something"; fi
grep -q "^[0-9TZ:-]*	return	ok	" "$H/record/journal.tsv" || fail "the return is not in the journal"
play ok "status after the return" --tags status
said "recovery time: return from"
play ok "the return again" --tags return
said "Nothing to do"
pass "the return after stage 5: refuses and names the count; with the acceptance copies and verifies first, then writer, readers and evictor on MinIO; deletes nothing"

# ---- host G: the return after stage 7 --------------------------------------------------
through_stage4 host-g
play ok "host G, stages 5 to 7" --tags stop-first-writer,consolidate,record "${CONFIRM[@]}"
put_object rustfs 2026/12/05/03/after-consolidate.ndjson 1 4
play refuse "host G, the return without the acceptance" --tags return
said "RustFS holds 4 audit event(s) that MinIO lacks"
[ "$(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT)" = "$RUSTFS_EP" ] || fail "the refused return moved the main writer"
play ok "host G, the return with the acceptance" --tags return "${ACCEPT[@]}"
order="$(world get roles | python3 -c 'import json,sys; print(" ".join("%s:%s" % (x["name"], x["store"]) for x in json.load(sys.stdin) if x["role"] == "audit-subscriber")[-60:])')"
case "$order" in *"audit-subscriber-rustfs:rustfs audit-subscriber:minio") ;; *) fail "the second writer did not start before the main writer moved: $order" ;; esac
[ "$(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT) $(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "$MINIO_EP $MINIO_EP" ] || fail "the site is not on MinIO"
world get containers | grep -q audit-subscriber-rustfs && fail "the return left the second writer"
[ "$(record 'd["returns"][0]["main_writer_was"]') $(record 'd["returns"][0]["rustfs_only_events"]')" = "rustfs 4" ] || fail "the return after stage 7 is not recorded"
pass "the return after stage 7: the second writer covers the main writer's move; then the site is on MinIO"

# ---- host J: a site with no evictor ---------------------------------------------------
new_host host-j
rm -f "$H/evictor/config.json"
printf 'audit_fifo_evict_enabled: false\n' >> "$H/vars.yml"
UNSET=FIXTURE_SITE_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY play ok "no evictor: the preflight needs no evictor secret" --tags preflight
said "evictor: not installed and not declared on this site"
UNSET=FIXTURE_SITE_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY play ok "no evictor: stage 2" --tags second-writer
day_report "$(age_overlap)" 10 10 > "$WORK/day-host-j.json"
UNSET=FIXTURE_SITE_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY play ok "no evictor: stages 3 to 7" --tags overlap,readers,stop-first-writer,consolidate,record \
  -e "{\"rustfs_cutover_compare_reports\": [\"$WORK/day-host-j.json\"]}" "${CONFIRM[@]}"
world get roles | grep -q '"role": "audit-fifo-evict"' && fail "a site with no evictor had the evictor role run"
[ "$(record 'd["stages"]["readers"]["evictor"]') $(record 'len([x for x in d["to_commit"] if "audit_fifo_evict_secret_envvar" in x])')" = "not installed on this host 0" ] \
  || fail "a site with no evictor is told to commit an evictor secret name"
touch "$H/evictor/config.json"
UNSET=FIXTURE_SITE_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY play refuse "an evictor on the host: its secret is required" --tags preflight
said "Not set in the operator environment: FIXTURE_SITE_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY"
pass "a site with no evictor passes without the evictor secret, moves no evictor and commits no evictor secret name; with an evictor the secret is required"

# ---- host H: stage 5 interrupted ------------------------------------------------------
through_stage4 host-h
# As a run killed before it signalled the writer: the stage began in the record, the writer runs.
python3 - "$H/record/cutover.json" <<'PY2'
import json, sys, time
d = json.load(open(sys.argv[1]))
d["stages"]["stop-first-writer"] = {"started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "started_epoch": int(time.time()), "confirmed_for_site": "fixture-site"}
json.dump(d, open(sys.argv[1], "w"))
PY2
play ok "status with a stage begun and not complete" --tags status
said "stages begun and not complete: stop-first-writer"
# As a run killed after it signalled the writer: the writer has stored its last batch and stopped.
world set containers.audit-subscriber.status '"exited"'
world set stores.minio.last_flush "$(python3 -c 'import time; print(time.time() + 1)')"
S="$(stops)"
play ok "stage 5 after an interrupted stop" --tags stop-first-writer "${CONFIRM[@]}"
said "This run finishes that handover"
[ "$(stops)" = "$S" ] || fail "the run that finished an interrupted stop signalled the writer again"
[ "$(record '"completed_at" in d["stages"]["stop-first-writer"]') $(record 'd["stages"]["stop-first-writer"]["first_writer_stop"]["resumed"]')" = "True True" ] || fail "the interrupted stop is not recorded as finished"
through_stage4 host-i
python3 - "$H/record/cutover.json" <<'PY2'
import json, sys, time
d = json.load(open(sys.argv[1]))
d["stages"]["stop-first-writer"] = {"started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "started_epoch": int(time.time()), "confirmed_for_site": "fixture-site"}
json.dump(d, open(sys.argv[1], "w"))
PY2
play ok "rollback after stage 5 began and the writer never stopped" --tags rollback
[ "$(world get containers.audit-subscriber.status) $(world get containers.audit-subscriber.restarts) $(record 'd["stages"]')" = "running 0 {}" ] || fail "the rollback after an interrupted stage 5 is wrong"
pass "stage 5 interrupted: the next run finishes a stop that was sent and does not signal again; the rollback works when the writer never stopped"

# ---- host K: stage 5 run again while the first writer still drains ---------------------
# A run signalled the writer 60 s ago and was killed. The writer drains for up
# to 70 s, so it still shows running, and the next run signals it again. The
# handover boundary must stay at the first signal: from then on MinIO lacks
# events, and the object RustFS stored 20 s ago holds some of them.
through_stage4 host-k
BEGUN="$(python3 - "$H/record/cutover.json" <<'PY2'
import json, sys, time
d = json.load(open(sys.argv[1]))
t = int(time.time()) - 60
d["stages"]["stop-first-writer"] = {"started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t)), "started_epoch": t, "confirmed_for_site": "fixture-site"}
json.dump(d, open(sys.argv[1], "w"))
print(t)
PY2
)"
put_object rustfs 2026/12/05/04/during-the-drain.ndjson 20 2
S="$(stops)"
play ok "stage 5 again while the first writer drains" --tags stop-first-writer "${CONFIRM[@]}"
[ "$(stops)" = "$((S + 1))" ] || fail "the run did not stop the first writer that still ran"
[ "$(record 'd["stages"]["stop-first-writer"]["started_epoch"]') $(record 'd["stages"]["stop-first-writer"]["first_writer_stop"]["started_epoch"]')" = "$BEGUN $BEGUN" ] \
  || fail "the rerun moved the start of the stop later than the first signal ($BEGUN)"
[ "$(record 'd["stages"]["stop-first-writer"]["handover_boundary"]')" = "$(python3 -c 'import sys,time; print(time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(int(sys.argv[1]))))' "$BEGUN")" ] \
  || fail "the handover boundary is not the first signal"
play refuse "the return counts what RustFS stored during the drain" --tags return
said "RustFS holds 2 audit event(s) that MinIO lacks, in 1 object(s)"
pass "stage 5 run again during the drain keeps the first signal as the boundary, so the return counts the events stored in between"

# ---- host L: stage 6 killed after the second writer was removed ----------------------
# A run killed between `compose down` of the second writer and the record of
# the stage leaves the main writer storing to RustFS, the second writer gone,
# and stage 6 not recorded. The next run must finish the stage, not tell the
# operator to start a container that no longer exists.
through_stage4 host-l
play ok "host L, stage 5" --tags stop-first-writer "${CONFIRM[@]}"
python3 - "$H/world.json" "$RUSTFS_EP" <<'PY2'
import json, sys
w = json.load(open(sys.argv[1]))
main = w["containers"]["audit-subscriber"]
# The role recreated it on RustFS: a new container with new counters.
main["status"], main["env"]["AUDIT_SUBSCRIBER_S3_ENDPOINT"] = "running", sys.argv[2]
main["metrics"] = {"uploaded": 3, "write_errors": 0, "drops": 0}
del w["containers"]["audit-subscriber-rustfs"]
json.dump(w, open(sys.argv[1], "w"))
PY2
S="$(stops)"
play ok "stage 6 after a run killed once the second writer was removed" --tags consolidate
said "the second writer was removed by an earlier run of this stage"
[ "$(stops)" = "$S" ] || fail "the run signalled a writer that was already gone"
[ "$(record '"completed_at" in d["stages"]["consolidate"]') $(world get containers.audit-subscriber.status) $(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT)" = "True running $RUSTFS_EP" ] \
  || fail "the interrupted stage 6 is not finished with the main writer on RustFS"
play ok "host L, stage 7" --tags record
pass "stage 6 killed after the second writer was removed: the next run finishes it with the main writer on RustFS"

# ---- host M: the return with no writer running at all ---------------------------------
# After stage 5 the second writer died: no writer stores anywhere, and every
# event is lost until one runs. The return starts the MinIO writer before it
# counts and copies, which can take hours; a refusal leaves that writer running.
through_stage4 host-m
play ok "host M, stage 5" --tags stop-first-writer "${CONFIRM[@]}"
world set containers.audit-subscriber-rustfs.status '"exited"'
put_object rustfs 2026/12/05/05/before-the-writer-died.ndjson 1 2
play refuse "host M, the return with no writer, the count not accepted" --tags return
said "RustFS holds 2 audit event(s) that MinIO lacks, in 1 object(s)"
said "No audit writer was running, so the main writer was started on MinIO first"
[ "$(world get containers.audit-subscriber.status) $(world get containers.audit-subscriber.env.AUDIT_SUBSCRIBER_S3_ENDPOINT)" = "running $MINIO_EP" ] \
  || fail "the return with no writer running did not start the MinIO writer before it counted"
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "$RUSTFS_EP" ] || fail "the refused return moved a reader"
[ "$(world get stores.minio | python3 -c 'import json,sys; print(len(json.load(sys.stdin).get("objects", {})))')" = 0 ] || fail "the refused return copied an object"
play ok "host M, the return with the acceptance" --tags return "${ACCEPT[@]}"
[ "$(world get stores.minio.objects | python3 -c 'import json,sys; print(sorted(json.load(sys.stdin)))')" = "['2026/12/05/05/before-the-writer-died.ndjson']" ] \
  || fail "the object that held the events is not on MinIO"
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT) $(record 'd["stages"]') $(record 'd["returns"][0]["main_writer_was"]')" = "$MINIO_EP {} stopped" ] \
  || fail "the return with no writer is not finished and recorded"
pass "the return with no writer running starts the MinIO writer first, then counts, copies and moves the readers"

# ---- host N: the return soon after a failed handover, and a site with minio_enabled: false
# A RustFS object stored shortly after MinIO's gap ended still holds events
# from the gap. A return that starts less than one margin after the gap ended
# must count that object, not stop one margin before its own start.
through_stage4 host-n
play refuse "host N, rollback while the site declares minio_enabled: false" --tags rollback -e minio_enabled=false
said "declare minio_enabled: false"
[ "$(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT) $(world get containers.audit-subscriber-rustfs.status)" = "$RUSTFS_EP running" ] \
  || fail "the refused rollback moved a reader or stopped the second writer"
world set freeze_on_stop '"rustfs"'
play refuse "host N, stage 5 fails" --tags stop-first-writer "${CONFIRM[@]}"
world set freeze null
age="$(python3 -c 'import sys,time,datetime as d; end=d.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=d.timezone.utc).timestamp(); print(time.time() - (end + 5))' "$(record 'd["minio_gaps"][0]["until"]')")"
put_object rustfs 2026/12/05/06/just-after-the-gap.ndjson "$age" 3
MARGIN=(-e rustfs_cutover_compare_margin_seconds=30)
play refuse "host N, the return counts an object stored just after the gap" --tags return "${MARGIN[@]}"
said "RustFS holds 3 audit event(s) that MinIO lacks, in 1 object(s)"
said "MinIO had no writer until"
play refuse "host N, the return while the site declares minio_enabled: false" --tags return "${MARGIN[@]}" "${ACCEPT[@]}" -e minio_enabled=false
said "declare minio_enabled: false"
[ "$(world get stores.minio | python3 -c 'import json,sys; print(len(json.load(sys.stdin).get("objects", {})))') $(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "0 $RUSTFS_EP" ] \
  || fail "the return refused for minio_enabled: false copied an object or moved a reader"
play ok "host N, the return with the acceptance" --tags return "${MARGIN[@]}" "${ACCEPT[@]}"
[ "$(world get stores.minio.objects | python3 -c 'import json,sys; print(sorted(json.load(sys.stdin)))')" = "['2026/12/05/06/just-after-the-gap.ndjson']" ] \
  || fail "the object stored just after the gap is not on MinIO"
[ "$(record 'd["returns"][0]["rustfs_only_events"]') $(world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT)" = "3 $MINIO_EP" ] \
  || fail "the return after a recent gap is not recorded with its count"
pass "the return soon after a failed handover counts the objects stored up to one margin past the gap; rollback and return refuse while the site declares minio_enabled: false"

# ---- host P: the return counts what RustFS stored just before the handover boundary ----
# The second writer stores an event up to one batch interval after receiving
# it, so the first writer's last batch can sit in a RustFS object stored before
# the boundary. When that batch never reached MinIO (killed at the limit, or
# "batch upload failed"), stage 5 says the return counts and copies it.
through_stage4 host-p
play ok "host P, stage 5" --tags stop-first-writer "${CONFIRM[@]}"
age="$(python3 -c 'import sys,time,datetime as d; b=d.datetime.strptime(sys.argv[1][:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=d.timezone.utc).timestamp(); print(time.time() - (b - 20))' "$(record 'd["stages"]["stop-first-writer"]["handover_boundary"]')")"
put_object rustfs 2026/12/05/07/just-before-the-boundary.ndjson "$age" 2
MARGIN=(-e rustfs_cutover_compare_margin_seconds=30)
play refuse "host P, the return counts an object stored just before the boundary" --tags return "${MARGIN[@]}"
said "RustFS holds 2 audit event(s) that MinIO lacks, in 1 object(s)"
play ok "host P, the return with the acceptance" --tags return "${MARGIN[@]}" "${ACCEPT[@]}"
[ "$(world get stores.minio.objects | python3 -c 'import json,sys; print(sorted(json.load(sys.stdin)))')" = "['2026/12/05/07/just-before-the-boundary.ndjson']" ] \
  || fail "the object stored just before the boundary is not on MinIO"
pass "the return counts and copies the events RustFS stored up to one margin before the handover boundary"

# ---- host O: a Postgres portal on an image without the schema installer (GB-586) ------
# Stage 4, the rollback and the return redeploy the portal through
# goat-zenoh-portal-store, which stops on such an image. They refuse first.
new_host host-o
PG=(-e portal_store=postgres)
world set portal_no_install_sql true
play refuse "preflight, a Postgres portal image without install-sql" --tags preflight "${PG[@]}"
said "GB-586: the portal image"
play ok "preflight, the same image on a SQLite portal" --tags preflight
play ok "preflight, the installer turned off" --tags preflight "${PG[@]}" -e portal_store_install_sql=false
world set portal_no_install_sql false
play ok "preflight, a Postgres portal image with install-sql" --tags preflight "${PG[@]}"
pass "a Postgres portal image without install-sql is refused before any stage moves the portal"

echo "PASS: rustfs-cutover and minio-retire stages ($N play runs)"
