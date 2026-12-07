#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# ops/ansible/roles/rustfs-cutover/tests/test-rounds-readers.sh
#
# The declared rounds of the readers (ADR 1222, the declarative cutover design):
# a reader (the portal's audit reader, the evictor) moves to RustFS, or back to
# MinIO, by a reviewed group_vars commit plus a run of the deploy, not by a tag
# on rustfs-cutover.yml. object-store-selector-guard.yml (ops/ansible/tasks)
# compares each reader's selector to the host's cutover record and tells the
# caller whether to converge, move, move back, or refuse.
#
# Against the same stand-in host as test-stages.sh (stubs/world.py, the stub
# `docker`/`df`/`du`/`stat` commands in stubs/bin, the stub consumer roles in
# stubs/roles, and the loopback health/metrics/Prometheus endpoints in
# stubs/server.py), with two sim roles (stubs/roles/sim-portal, sim-evictor)
# that run the real selector guard and the real before/after hooks of the
# portal and evictor roles around a stub deploy. What it checks:
#   - a reader that selects RustFS before round 1 (the mirror) has run refuses,
#     naming round 1 and the four-line shape of a stop (ROLLBACK, STOPPED,
#     DECISION, STATE);
#   - the writer guard (object-store-selector-guard.yml for audit_subscriber)
#     answers move_writer_handover only once round 2 (the readers) is done;
#   - a reader with no comparison ledger, or a ledger with a FAIL day, a short
#     lock or a writer error, refuses and names each unmet item;
#   - round 2 in the umbrella order: the portal moves and is checked first,
#     then the evictor, with eviction held measure-only until the readers
#     round completes; a converged run moves nothing again;
#   - a reader does not move back while MinIO is not shown the complete copy;
#     reverted, the portal moves back and is checked, and the evictor holds
#     eviction until it moves back too;
#   - stage 4 order outside the umbrella (evictor first, measure-only, then the
#     portal): a failed portal check stops with no eviction enabled, and the
#     next run resumes and enables it;
#   - a reader the cutover play (not a declaration) moved to RustFS: a routine
#     reader deploy in that window refuses and changes nothing, naming the
#     play that moved it and the way back (rollback or return).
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

# ---- the declared rounds of the readers ---------------------------------------
journal() { cut -f2,3 "$H/record/journal.tsv" | tr '\t' ' '; }
declare_() { python3 - "$H/vars.yml" "$1" "$2" <<'PY'
import sys
p, k, v = sys.argv[1:]
lines = [l for l in open(p).read().splitlines() if not l.startswith(k + ":")]
lines.append("%s: %s" % (k, v))
open(p, "w").write("\n".join(lines) + "\n")
PY
}
undeclare() { python3 - "$H/vars.yml" "$1" <<'PY'
import sys
p, k = sys.argv[1:]
text = open(p).read()
open(p, "w").write("\n".join(l for l in text.splitlines() if not l.startswith(k + ":")) + "\n")
PY
}
sim() { local want="$1" label="$2" roles="$3"; shift 3
  N=$((N + 1)); LOG="$WORK/run-$N.log"
  if env PATH="$HERE/stubs/bin:$PATH" ANSIBLE_CONFIG="$WORK/ansible.cfg" REAL_ROLES="$ROLES" ANSIBLE_ROLES_PATH="$HERE/stubs/roles:$ROLES" \
      ANSIBLE_FILTER_PLUGINS="$ANSIBLE_DIR/filter_plugins" ANSIBLE_LOCALHOST_WARNING=false ANSIBLE_INVENTORY_UNPARSED_WARNING=false \
      STUB_SITE_VARS="$H/vars.yml" ansible-playbook -i localhost, "$HERE/reader-round-play.yml" -e "{\"sim_roles\": $roles}" "$@" >"$LOG" 2>&1; then got=ok; else got=refuse; fi
  if [ "$got" != "$want" ]; then tail -60 "$LOG" >&2; fail "$label: expected $want, the play said $got (log above)"; fi
  LAST="$LOG"; }
ledger_day() { day_report "$@" >> "$H/compare/days.jsonl"; }
day_report() { python3 -c 'import datetime, json, sys
since = datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ")
print(json.dumps({"since": sys.argv[1], "until": (since + datetime.timedelta(days=1)).strftime("%Y-%m-%dT%H:%M:%SZ"),
                  "status": sys.argv[4] if len(sys.argv) > 4 else "PASS", "missing_in_target": 0, "source_events": int(sys.argv[2]), "target_events": int(sys.argv[3])}))' "$@"; }
site_round() { declare_ object_store_cutover_record_path "\"$H/record/cutover.json\""; declare_ rustfs_cutover_compare_ledger_path "\"$H/compare/days.jsonl\""; mkdir -p "$H/compare"; }
portal_ep() { world get containers.goat-zenoh-portal.env.PORTAL_AUDIT_S3_ENDPOINT; }

# ---- host D: portal first, then the evictor (the umbrella order) -----------------
new_host host-d; site_round
sim ok "no declaration, no record: converged" '["sim-portal", "sim-evictor"]'
[ ! -e "$H/record/cutover.json" ] || fail "a converged run wrote the record"
declare_ portal_audit_object_store rustfs
sim refuse "reader before round 1" '["sim-portal"]'
said "Round 1 comes first"; said "STOPPED: portal_audit_object_store is rustfs"; said "ROLLBACK: Remove the line portal_audit_object_store: rustfs"; said "DECISION:"
[ "$(portal_ep)" = "$MINIO_EP" ] || fail "a refused reader moved"
pass "a reader that skips round 1 refuses, with four lines"
undeclare portal_audit_object_store
play ok "round 1 stand-in: stages 1 and 2" --tags preflight,second-writer
declare_ audit_subscriber_object_store rustfs
cat > "$WORK/writer-guard.yml" <<EOF2
- hosts: localhost
  gather_facts: false
  vars_files: ["$H/vars.yml"]
  tasks:
    - ansible.builtin.include_tasks: $(cd "$ANSIBLE_DIR" && pwd)/tasks/object-store-selector-guard.yml
      vars: {object_store_guard_consumer: audit_subscriber, object_store_guard_selected: "{{ audit_subscriber_object_store | default('minio') }}", object_store_guard_variable: audit_subscriber_object_store}
    - ansible.builtin.debug: {msg: "VERDICT={{ object_store_guard_verdict }}"}
EOF2
wg() { local want="$1" label="$2"; N=$((N + 1)); LOG="$WORK/run-$N.log"; LAST="$LOG"
  if env PATH="$HERE/stubs/bin:$PATH" ANSIBLE_CONFIG="$WORK/ansible.cfg" ANSIBLE_ROLES_PATH="$HERE/stubs/roles:$ROLES" ANSIBLE_FILTER_PLUGINS="$ANSIBLE_DIR/filter_plugins" \
     ansible-playbook -i localhost, -c local "$WORK/writer-guard.yml" >"$LOG" 2>&1; then got=ok; else got=refuse; fi
  [ "$got" = "$want" ] || { tail -40 "$LOG" >&2; fail "$label: expected $want, got $got"; }; }
wg refuse "writer before round 2"
said "Round 2 comes first"
pass "the writer that skips round 2 refuses and names round 2"
undeclare audit_subscriber_object_store
declare_ portal_audit_object_store rustfs
declare_ portal_audit_s3_secret_key_envvar FIXTURE_SITE_RUSTFS_PORTAL_AUDIT_S3_SECRET_KEY
sim refuse "reader, no ledger" '["sim-portal"]'
said "is absent: the object-store-compare timer has not run on this host yet"
said "ROLLBACK: None needed: nothing moved"
[ "$(portal_ep)" = "$MINIO_EP" ] || fail "a reader moved with no ledger"
[ "$(record 'd.get("consumers", {}).get("portal_audit", "minio")')" = minio ] || fail "the record moved with no ledger"
pass "no ledger: the reader refuses, names the timer, nothing moved"
START="$(age_overlap)"
ledger_day "$START" 100 100 FAIL
sim refuse "reader, a FAIL day" '["sim-portal"]'
said "is FAIL"; said "0 clean day(s) of 1"
: > "$H/compare/days.jsonl"; ledger_day "$START" 100 100
world set stores.rustfs.object_lock_days 7
world set containers.audit-subscriber.metrics '{"uploaded": 130, "write_errors": 9, "drops": 0}'
sim refuse "reader, lock and writer both bad" '["sim-portal"]'
said "expected 30 days"; said "A writer failed a write"
world set stores.rustfs.object_lock_days 30
world set containers.audit-subscriber.metrics '{"uploaded": 130, "write_errors": 2, "drops": 0}'
pass "the evidence names every unmet item (a FAIL day; the lock and a writer at once)"
declare_ audit_fifo_evict_object_store rustfs
declare_ audit_fifo_evict_secret_envvar FIXTURE_SITE_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY
sim ok "round 2: portal then evictor" '["sim-portal", "sim-evictor"]'
[ "$(portal_ep)" = "$RUSTFS_EP" ] || fail "the portal does not read RustFS"
[ "$(world get evictor.store) $(world get evictor.enabled)" = "rustfs True" ] || fail "the evictor is $(world get evictor.store) $(world get evictor.enabled)"
[ "$(record 'd["stages"]["readers"]["completed_at"] is not None') $(record 'd["stages"]["readers"]["eviction_enabled"]') $(record 'd["consumers"]["portal_audit"]') $(record 'd["consumers"]["audit_fifo_evict"]')" = "True True rustfs rustfs" ] || fail "record: $(record 'd')"
[ "$(record 'd["stages"]["overlap"]["compare"]["ok"]')" = True ] || fail "overlap not recorded"
[ "$(record 'd["moved_by"]["portal_audit"]') $(record 'd["moved_by"]["audit_fifo_evict"]')" = "declaration declaration" ] || fail "moved_by after the declared round: $(record 'd.get("moved_by")')"
journal | tail -6
pass "round 2 in the umbrella order: portal moved and checked, evictor last with eviction as declared; overlap and readers recorded"
J="$(journal | grep -c "readers start")"
sim ok "round 2 again: converged, nothing moves" '["sim-portal", "sim-evictor"]'
[ "$(journal | grep -c "readers start")" = "$J" ] || fail "a converged run began a reader move"

wg ok "writer may now hand over" ; said "VERDICT=converged"
declare_ audit_subscriber_object_store rustfs; wg ok "writer verdict"; said "VERDICT=move_writer_handover"; undeclare audit_subscriber_object_store
pass "after round 2: readers converged; the writer guard answers move_writer_handover"
# revert round 2
declare_ portal_audit_object_store minio; undeclare portal_audit_s3_secret_key_envvar
world set containers.audit-subscriber.restarts 1
sim refuse "move back while the first writer restarted" '["sim-portal"]'
said "MinIO is not shown to be the complete copy"; said "ROLLBACK: Set portal_audit_object_store: rustfs again"
[ "$(portal_ep)" = "$RUSTFS_EP" ] || fail "a refused move back moved the portal"
world set containers.audit-subscriber.restarts 0
pass "a reader does not move back while MinIO is not shown complete"
sim ok "round 2 reverted: the portal moves back" '["sim-portal"]'
[ "$(portal_ep)" = "$MINIO_EP" ] || fail "the portal did not move back"
[ "$(record 'd["consumers"]["portal_audit"]') $(record '"readers" in d["stages"]') $(record 'len(d["readers_returned"])')" = "minio False 1" ] || fail "record after back: $(record 'd')"
sim ok "evictor on RustFS while the portal is back: eviction held" '["sim-evictor"]'
[ "$(world get evictor.store) $(world get evictor.enabled)" = "rustfs False" ] || fail "eviction not held: $(world get evictor.store) $(world get evictor.enabled)"
declare_ audit_fifo_evict_object_store minio; undeclare audit_fifo_evict_secret_envvar
sim ok "the evictor moves back" '["sim-evictor"]'
[ "$(world get evictor.store) $(world get evictor.enabled) $(record 'd["consumers"]["audit_fifo_evict"]')" = "minio True minio" ] || fail "evictor back: $(world get evictor)"
pass "revert of round 2: portal back and checked on MinIO, the evictor holds eviction until it moves back too"

# ---- host F: the evictor first, then the portal (stage 4 order) ------------------
new_host host-f; site_round
play ok "round 1 stand-in" --tags preflight,second-writer
START="$(age_overlap)"; ledger_day "$START" 100 100
declare_ audit_fifo_evict_object_store rustfs; declare_ audit_fifo_evict_secret_envvar FIXTURE_SITE_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY
sim ok "the evictor alone" '["sim-evictor"]'
[ "$(world get evictor.store) $(world get evictor.enabled)" = "rustfs False" ] || fail "the evictor moved without holding eviction"
declare_ portal_audit_object_store rustfs; declare_ portal_audit_s3_secret_key_envvar FIXTURE_SITE_RUSTFS_PORTAL_AUDIT_S3_SECRET_KEY
world set break_portal true
sim refuse "the portal fails its check" '["sim-portal"]'
said "The portal audit reader is not reading"; said "STOPPED at the readers' round (portal-after)"; said "ROLLBACK: Both writers are running"
world set break_portal null; world set containers.goat-zenoh-portal.log '""'
[ "$(world get evictor.enabled)" = False ] || fail "eviction enabled after a failed portal check"
sim ok "the portal again: resume" '["sim-portal"]'
[ "$(world get evictor.store) $(world get evictor.enabled) $(record 'd["stages"]["readers"]["eviction_enabled"]')" = "rustfs True True" ] || fail "the portal did not finish the round"
pass "stage 4 order: evictor measure-only first; a failed portal check stops with four lines and no eviction; the next run resumes and enables eviction"
# ---- host G: the readers moved by the cutover play, then a routine reader deploy ---
# In the tag-driven flow the site's selectors still say minio between stage 4
# and stage 7. A routine deploy of the portal or the evictor in that window
# must refuse, not move the reader back.
new_host host-g; site_round
play ok "tag flow: stages 1 and 2" --tags preflight,second-writer
day_report "$(age_overlap)" 10 10 > "$WORK/day-g.json"
play ok "tag flow: stages 3 and 4" --tags overlap,readers -e "{\"rustfs_cutover_compare_reports\": [\"$WORK/day-g.json\"]}"
[ "$(record 'd["moved_by"]["portal_audit"]') $(record 'd["moved_by"]["audit_fifo_evict"]')" = "play play" ] || fail "moved_by after the play: $(record 'd.get("moved_by")')"
snap() { echo "$(cksum < "$H/record/cutover.json") $(cksum < "$H/record/journal.tsv") $(world get containers | cksum) $(world get roles | cksum) $(world get evictor | cksum)"; }
S0="$(snap)"
sim refuse "a routine portal deploy while the play holds the portal on RustFS" '["sim-portal"]'
said "STOPPED: portal_audit_object_store is minio"
said "The cutover play (rustfs-cutover.yml --tags readers) moved this reader to RustFS"
said "--tags rollback while the first writer has not stopped, or --tags return"
said "ROLLBACK: None needed: nothing moved"; said "STATE: "; said "DECISION: "
sim refuse "a routine evictor deploy while the play holds the evictor on RustFS" '["sim-evictor"]'
said "STOPPED: audit_fifo_evict_object_store is minio"
[ "$(portal_ep) $(world get evictor.store)" = "$RUSTFS_EP rustfs" ] || fail "a routine deploy moved a reader the play moved"
[ "$(snap)" = "$S0" ] || fail "a refused routine deploy changed the record, the journal, a container, a role or the evictor"
pass "a reader the cutover play moved: a routine reader deploy refuses with four lines and changes nothing"
echo "PASS: rounds-readers ($N play runs)"
