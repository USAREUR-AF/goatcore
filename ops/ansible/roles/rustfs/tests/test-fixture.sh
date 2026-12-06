#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# ops/ansible/roles/rustfs/tests/test-fixture.sh
#
# Local fixture test for the RustFS role. It renders the role's own templates
# with the role's own defaults (through Ansible's template module, so a
# template or default that changes is what gets tested), starts the compose
# project with the pinned images, runs mc-init twice, and then checks the
# behaviour the audit tier depends on:
#
#   - the init script is idempotent;
#   - an object written with no retention headers (which is how the audit
#     writer writes) is locked by the bucket default;
#   - a write-only user cannot delete, a read-only user cannot write;
#   - a GOVERNANCE-locked version is refused to root without bypass, and
#     removed by the evictor identity with bypass;
#   - a COMPLIANCE-locked version is refused even with bypass;
#   - both audit lifecycle rules are present.
#
# With FIXTURE_TLS=1 the same checks run against the role's native TLS
# rendering: a throwaway CA and leaf are generated, staged under the file names
# RustFS reads (rustfs_cert.pem, rustfs_key.pem), and every client call uses
# https with that CA. Two more checks run then: the container healthcheck (https
# on 127.0.0.1, verified for the service name) reports healthy, and a plain
# http request to the port is not answered with a 200.
#
# Needs docker, ansible and openssl. Uses generated credentials, a private
# docker network and a temporary directory; all are removed on exit.
#
# Run:  ops/ansible/roles/rustfs/tests/test-fixture.sh
#       FIXTURE_TLS=1 ops/ansible/roles/rustfs/tests/test-fixture.sh

set -euo pipefail

ROLE="$(cd "$(dirname "$0")/.." && pwd)"
REPO_ROOT="$(cd "$ROLE/../../../.." && pwd)"
WORK="$(mktemp -d -t rustfs-role-fixture-XXXXXX)"
PROJECT="rustfsfixture$$"
umask 077

cleanup() {
  local compose=(docker compose -f "$WORK/compose/docker-compose.yml" -p "$PROJECT" --profile init)
  # RustFS writes its data as its own UID. A runner that is not root cannot
  # remove those files, so they are removed from inside a container, as root.
  if [ -f "$WORK/compose/docker-compose.yml" ]; then
    "${compose[@]}" run --rm -T --no-deps -u 0 -v "$WORK/data:/wipe" --entrypoint /bin/sh mc-init \
      -c 'rm -rf /wipe/* /wipe/.[!.]*' </dev/null >/dev/null 2>&1 || true
  fi
  "${compose[@]}" down -v >/dev/null 2>&1 || true
  rm -rf "$WORK" || echo "warning: could not remove $WORK" >&2
}
trap cleanup EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "ok: $*"; }

RUSTFS_ROOT_USER="fixture$(openssl rand -hex 6)"
RUSTFS_ROOT_PASSWORD="$(openssl rand -hex 24)"
FIXTURE_WRITER_SECRET="$(openssl rand -hex 24)"
FIXTURE_READER_SECRET="$(openssl rand -hex 24)"
FIXTURE_EVICTOR_SECRET="$(openssl rand -hex 24)"
export RUSTFS_ROOT_USER RUSTFS_ROOT_PASSWORD FIXTURE_WRITER_SECRET FIXTURE_READER_SECRET FIXTURE_EVICTOR_SECRET
PORT=19010
TLS="${FIXTURE_TLS:-0}"
STORE_HOST="rustfs.fixture.test"
if [ "$TLS" = 1 ]; then SCHEME=https; MC_STORE="$STORE_HOST"; else SCHEME=http; MC_STORE=rustfs; fi

mkdir -p "$WORK/compose/policies" "$WORK/data" "$WORK/src"
chmod 0777 "$WORK/data"   # the container UID differs from the developer's

# Synthetic stand-ins for a deployment's own write and read policies. The
# evictor policy is the real one this repository ships.
cat > "$WORK/src/audit-write.json" <<'JSON'
{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["s3:PutObject"],"Resource":["arn:aws:s3:::audit-integrity/*"]}]}
JSON
cat > "$WORK/src/audit-read.json" <<'JSON'
{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["s3:ListBucket"],"Resource":["arn:aws:s3:::audit-integrity"]},{"Effect":"Allow","Action":["s3:GetObject"],"Resource":["arn:aws:s3:::audit-integrity/*"]}]}
JSON

# Overrides go in as extra vars: play `vars:` would lose to the defaults file.
cat > "$WORK/overrides.yml" <<EOF2
ansible_date_time: {iso8601: "fixture"}
rustfs_compose_dir: "$WORK/compose"
rustfs_data_root: "$WORK/data"
rustfs_container_name: "$PROJECT"
rustfs_network_name: "$PROJECT-net"
rustfs_api_port: $PORT
rustfs_memory_limit: 2G
rustfs_audit_bucket_quota_gib: 1
rustfs_extra_users:
  - {name: fixture-writer, policy_name: audit-write, policy_src: "$WORK/src/audit-write.json", secret_envvar: FIXTURE_WRITER_SECRET}
  - {name: fixture-reader, policy_name: audit-read, policy_src: "$WORK/src/audit-read.json", secret_envvar: FIXTURE_READER_SECRET}
  - {name: fixture-evictor, policy_name: audit-evict, policy_src: "$REPO_ROOT/ops/minio/policies/audit-evict.json", secret_envvar: FIXTURE_EVICTOR_SECRET}
EOF2
if [ "$TLS" = 1 ]; then
  # A throwaway CA and one leaf for the service name, staged as tasks/tls.yml
  # stages them. The role's own verification command is run on the pair.
  mkdir -p "$WORK/tls/certs"
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=fixture storage CA" \
    -keyout "$WORK/tls/ca.key" -out "$WORK/tls/ca.crt" >/dev/null 2>&1
  openssl req -newkey rsa:2048 -nodes -subj "/CN=$STORE_HOST" \
    -keyout "$WORK/tls/certs/rustfs_key.pem" -out "$WORK/tls/leaf.csr" >/dev/null 2>&1
  printf 'subjectAltName=DNS:%s\nextendedKeyUsage=serverAuth\n' "$STORE_HOST" > "$WORK/tls/ext.cnf"
  openssl x509 -req -in "$WORK/tls/leaf.csr" -CA "$WORK/tls/ca.crt" -CAkey "$WORK/tls/ca.key" -CAcreateserial \
    -days 2 -extfile "$WORK/tls/ext.cnf" -out "$WORK/tls/certs/rustfs_cert.pem" >/dev/null 2>&1
  cp "$WORK/tls/ca.crt" "$WORK/tls/certs/ca.crt"
  openssl verify -purpose sslserver -CAfile "$WORK/tls/ca.crt" -verify_hostname "$STORE_HOST" "$WORK/tls/certs/rustfs_cert.pem" >/dev/null \
    || fail "the fixture leaf does not verify for $STORE_HOST"
  chmod 0755 "$WORK/tls" "$WORK/tls/certs"
  chmod 0644 "$WORK/tls/ca.crt" "$WORK/tls/certs/"*   # the container UID differs from the developer's
  cat >> "$WORK/overrides.yml" <<EOF2
rustfs_tls_enabled: true
rustfs_service_host: "$STORE_HOST"
rustfs_tls_dir: "$WORK/tls/certs"
rustfs_client_ca_path: "$WORK/tls/ca.crt"
EOF2
fi
cat > "$WORK/render.yml" <<EOF2
- hosts: localhost
  connection: local
  become: false
  gather_facts: false
  vars_files:
    - "$ROLE/defaults/main.yml"
  tasks:
    - ansible.builtin.template: {src: "$ROLE/templates/{{ item.src }}", dest: "$WORK/compose/{{ item.dest }}", mode: "{{ item.mode }}"}
      loop:
        - {src: docker-compose.yml.j2, dest: docker-compose.yml, mode: "0640"}
        - {src: env.j2, dest: .env, mode: "0600"}
        - {src: mc-extra-users.env.j2, dest: mc-extra-users.env, mode: "0644"}
        - {src: mc-init.sh.j2, dest: mc-init.sh, mode: "0644"}
    - ansible.builtin.copy: {src: "{{ item.policy_src }}", dest: "$WORK/compose/policies/{{ item.policy_name }}.json", mode: "0644"}
      loop: "{{ rustfs_extra_users }}"
EOF2
# An empty config: render with stock settings, not the repository's ansible.cfg.
: > "$WORK/ansible.cfg"
ANSIBLE_CONFIG="$WORK/ansible.cfg" ANSIBLE_LOCALHOST_WARNING=false ANSIBLE_INVENTORY_UNPARSED_WARNING=false \
  ansible-playbook -i localhost, -e "@$WORK/overrides.yml" "$WORK/render.yml" >"$WORK/render.log" 2>&1 || { cat "$WORK/render.log"; fail "templates did not render"; }
chmod 0755 "$WORK" "$WORK/compose" "$WORK/compose/policies"
pass "role templates render with role defaults"

dc() { docker compose -f "$WORK/compose/docker-compose.yml" -p "$PROJECT" "$@"; }
# mc as a named identity, from the role's own client image, on the fixture network.
mc_as() {
  local user="$1" secret="$2"; shift 2
  dc run --rm -T -e "MC_HOST_t=$SCHEME://$user:$secret@$MC_STORE:$PORT" --entrypoint mc mc-init "$@"
}
root() { mc_as "$RUSTFS_ROOT_USER" "$RUSTFS_ROOT_PASSWORD" "$@"; }
# put_as <user> <secret> <text> <target>: store one small object as that user.
# It writes the text to a file in the client container and copies the file.
# `mc pipe` is not used: for a stream of unknown length the client reserves one
# part buffer sized for the largest object S3 allows (about 512 MiB), and the
# kernel then kills it inside the 512M limit of the mc-init service in some
# runs (lab run, 2026-12-05: 6 of 19 fixture runs). A file has a known size and
# is sent in one request.
put_as() {
  local user="$1" secret="$2" text="$3" target="$4"
  dc run --rm -T -e "MC_HOST_t=$SCHEME://$user:$secret@$MC_STORE:$PORT" -e "FIXTURE_TEXT=$text" --entrypoint sh mc-init \
    -c 'f="$(mktemp)" && printf "%s\n" "$FIXTURE_TEXT" > "$f" && mc cp "$f" "$1"' put "$target"
}

dc up -d rustfs >"$WORK/up.log" 2>&1 || { cat "$WORK/up.log"; fail "the server did not start"; }
dc run --rm -T mc-init >"$WORK/init1.log" 2>&1 || { cat "$WORK/init1.log"; dc logs rustfs | tail -30; fail "first mc-init failed"; }
grep -q "^created: bucket audit-integrity with Object Lock" "$WORK/init1.log" || fail "first run did not create the audit bucket"
pass "server healthy; first mc-init created the buckets"

if [ "$TLS" = 1 ]; then
  grep -q 'RUSTFS_TLS_PATH: "/certs"' "$WORK/compose/docker-compose.yml" || fail "TLS on, and the compose file does not set RUSTFS_TLS_PATH"
  [ "$(docker inspect -f '{{.State.Health.Status}}' "$PROJECT")" = healthy ] || fail "TLS on, and the https healthcheck on 127.0.0.1 does not report healthy"
  plain="$(docker exec "$PROJECT" curl -s -o /dev/null -m 5 -w '%{http_code}' "http://127.0.0.1:$PORT/health" || true)"
  [ "$plain" != 200 ] || fail "TLS on, and the port still answers plain http with 200"
  pass "TLS: healthcheck healthy over https on 127.0.0.1; plain http is not served (status ${plain:-none})"
fi

dc run --rm -T mc-init >"$WORK/init2.log" 2>&1 || { cat "$WORK/init2.log"; fail "second mc-init failed"; }
if grep -q "^created:" "$WORK/init2.log"; then fail "second mc-init created something: not idempotent"; fi
pass "second mc-init created nothing"

root retention info --default t/audit-integrity | grep -q GOVERNANCE || fail "audit bucket default is not GOVERNANCE"
root retention info --default t/runtime-detection-archive | grep -q COMPLIANCE || fail "runtime-detection bucket default is not COMPLIANCE"
pass "default retention: audit GOVERNANCE, runtime-detection COMPLIANCE"

rules="$(root ilm rule export t/audit-integrity)"
for want in audit-integrity-three-tier audit-integrity-zombie-delete-markers NoncurrentVersionExpiration AbortIncompleteMultipartUpload; do
  grep -q "$want" <<<"$rules" || fail "audit lifecycle lacks $want"
done
pass "audit lifecycle carries both rules"

root quota info t/audit-integrity | grep -q "1.0 GiB" || fail "audit bucket quota not set"
pass "audit bucket quota set"

KEY="fixture-A/2026/01/01/00/1-1.ndjson"
put_as fixture-writer "$FIXTURE_WRITER_SECRET" '{"fixture":true}' "t/audit-integrity/$KEY" >/dev/null || fail "writer could not write"
root retention info "t/audit-integrity/$KEY" | grep -q GOVERNANCE || fail "object written without retention headers is not locked"
pass "write-only user writes; the object is locked by the bucket default"

# The readers (portal, panoscope, stethoscope, microscope) send plain signed
# GET, HEAD and ListObjectsV2 requests, so that is what is checked here.
# `mc cat` is NOT used for the read-only identity: on RustFS 1.0.6 it is
# refused under a GetObject-only policy although a plain signed GET succeeds.
signed() {  # signed <user> <secret> <curl args...>   prints the HTTP status
  local user="$1" secret="$2"; shift 2
  docker exec "$PROJECT" curl -s -o /dev/null -w '%{http_code}' ${CURL_TLS[@]+"${CURL_TLS[@]}"} \
    --aws-sigv4 "aws:amz:us-east-1:s3" --user "$user:$secret" "$@"
}
if [ "$TLS" = 1 ]; then
  CURL_TLS=(--cacert /certs/ca.crt --resolve "$STORE_HOST:$PORT:127.0.0.1")
  BASE="https://$STORE_HOST:$PORT/audit-integrity"
else
  CURL_TLS=()
  BASE="http://127.0.0.1:$PORT/audit-integrity"
fi
[ "$(signed fixture-reader "$FIXTURE_READER_SECRET" "$BASE/$KEY")" = 200 ] || fail "read-only user cannot GET an object"
[ "$(signed fixture-reader "$FIXTURE_READER_SECRET" -I "$BASE/$KEY")" = 200 ] || fail "read-only user cannot HEAD an object"
[ "$(signed fixture-reader "$FIXTURE_READER_SECRET" "$BASE?list-type=2&prefix=fixture-A/")" = 200 ] || fail "read-only user cannot list"
[ "$(signed fixture-reader "$FIXTURE_READER_SECRET" -X PUT --data x "$BASE/reader-wrote")" = 403 ] || fail "read-only user can write"
[ "$(signed fixture-reader "$FIXTURE_READER_SECRET" -X DELETE "$BASE/$KEY")" = 403 ] || fail "read-only user can delete"
[ "$(signed fixture-writer "$FIXTURE_WRITER_SECRET" "$BASE/$KEY")" = 403 ] || fail "write-only user can read"
pass "read-only user gets, heads and lists, and cannot write or delete; write-only user cannot read"

VID="$(root ls --versions --json "t/audit-integrity/$KEY" | python3 -c 'import json,sys; print(json.loads(sys.stdin.readline())["versionId"])')"
[ -n "$VID" ] || fail "no version id"
if mc_as fixture-writer "$FIXTURE_WRITER_SECRET" rm --version-id "$VID" "t/audit-integrity/$KEY" >/dev/null 2>&1; then fail "write-only user deleted a version"; fi
if root rm --version-id "$VID" "t/audit-integrity/$KEY" >/dev/null 2>&1; then fail "root deleted a GOVERNANCE-locked version without bypass"; fi
root cat --version-id "$VID" "t/audit-integrity/$KEY" | grep -q fixture || fail "locked version is gone"
pass "locked version refused to the writer and to root without bypass"

# The FIFO evictor (roles/audit-fifo-evict/files/evict.py) drives `mc --json`
# as its own identity and refuses any row it cannot parse. Check the shapes it
# reads, and the limits of its policy, before it is ever pointed at RustFS.
ev() { mc_as fixture-evictor "$FIXTURE_EVICTOR_SECRET" --json "$@"; }
ev du --versions t/audit-integrity | python3 -c '
import json, sys
rows = [json.loads(line) for line in sys.stdin if line.strip()]
assert len(rows) == 1 and rows[0].get("status") == "success" and type(rows[0].get("size")) is int, rows
' || fail "evictor: du --versions --json is not the shape evict.py reads"
ev ls --recursive --versions t/audit-integrity | python3 -c '
import json, sys
rows = [json.loads(line) for line in sys.stdin if line.strip()]
assert rows, "empty listing"
for row in rows:
    assert row.get("status") == "success" and isinstance(row.get("key"), str), row
    assert type(row.get("size")) is int and isinstance(row.get("versionId"), str) and row["versionId"], row
' || fail "evictor: ls --versions --json is not the shape evict.py reads"
put_as fixture-evictor "$FIXTURE_EVICTOR_SECRET" '{"trail":true}' t/audit-integrity/ops/eviction/2026/01/01/fixture.json >/dev/null || fail "evictor cannot write its trail"
if ev rm t/audit-integrity/ops/eviction/2026/01/01/fixture.json >/dev/null 2>&1; then fail "evictor deleted its own trail"; fi
if put_as fixture-evictor "$FIXTURE_EVICTOR_SECRET" x t/audit-integrity/fixture-A/evictor-wrote >/dev/null 2>&1; then fail "evictor wrote outside its trail prefix"; fi
pass "evictor identity: listing shapes parse, trail is write-only, no writes elsewhere"

mc_as fixture-evictor "$FIXTURE_EVICTOR_SECRET" rm --bypass --version-id "$VID" "t/audit-integrity/$KEY" >/dev/null || fail "evictor could not remove with governance bypass"
if root cat --version-id "$VID" "t/audit-integrity/$KEY" >/dev/null 2>&1; then fail "version still present after evictor bypass delete"; fi
pass "evictor identity removes a version with governance bypass"

put_as "$RUSTFS_ROOT_USER" "$RUSTFS_ROOT_PASSWORD" evidence t/runtime-detection-archive/evidence >/dev/null || fail "root could not write the COMPLIANCE object"
CVID="$(root ls --versions --json t/runtime-detection-archive/evidence | python3 -c 'import json,sys; print(json.loads(sys.stdin.readline())["versionId"])')"
if root rm --bypass --version-id "$CVID" t/runtime-detection-archive/evidence >/dev/null 2>&1; then fail "COMPLIANCE-locked version deleted"; fi
root cat --version-id "$CVID" t/runtime-detection-archive/evidence | grep -q evidence || fail "COMPLIANCE-locked version is gone"
pass "COMPLIANCE-locked version refused even to root with bypass"

echo "PASS: rustfs role fixture"
