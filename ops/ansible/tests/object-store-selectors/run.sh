#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# ops/ansible/tests/object-store-selectors/run.sh
#
# The three object store consumers (audit writer, portal audit reader, evictor)
# choose their store through one variable each (ADR 1222):
#
#   audit_subscriber_object_store, portal_audit_object_store,
#   audit_fifo_evict_object_store        minio (the default) or rustfs
#
# This test proves two things, with no host and no container:
#
#   1. With the selectors at their default, every consumer template renders the
#      same bytes as it does from another tree (--base <git ref>, by default the
#      merge base with origin/main), for a TLS fixture site and a plain HTTP
#      fixture site. A goatnet that has not started its move is unchanged.
#   2. With the selectors set to rustfs, each consumer renders the RustFS
#      endpoint, the RustFS secret variable and the shared storage CA, and the
#      second writer renders its own state directory, metrics port and local
#      tail. This is the positive control: the comparison in 1 can fail.
#
# Usage:
#   run.sh [--base <git ref>] [--keep <dir>]
#
# Needs ansible-core and git. Every credential is a fixed synthetic string.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../../.." && pwd)"
BASE=""
KEEP=""
while [ $# -gt 0 ]; do
  case "$1" in
    --base) BASE="$2"; shift 2 ;;
    --keep) KEEP="$2"; shift 2 ;;
    *) echo "usage: run.sh [--base <git ref>] [--keep <dir>]" >&2; exit 2 ;;
  esac
done
if [ -z "$BASE" ]; then
  BASE="$(git -C "$REPO" merge-base HEAD origin/main 2>/dev/null || true)"
  [ -n "$BASE" ] || { echo "run.sh: no origin/main to compare with; pass --base <git ref>" >&2; exit 2; }
fi

if [ -n "$KEEP" ]; then
  WORK="$KEEP"
  mkdir -p "$WORK"
else
  WORK="$(mktemp -d -t object-store-selectors-XXXXXX)"
  trap 'rm -rf "$WORK"' EXIT
fi
umask 077

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "ok: $*"; }

# Synthetic credentials, one per variable name the fixtures' sites read.
for site in FIXTURE_SITE FIXTURE_PLAIN; do
  for name in AUDIT_SUBSCRIBER_S3_ACCESS_KEY AUDIT_SUBSCRIBER_S3_SECRET_KEY PORTAL_AUDIT_S3_SECRET_KEY AUDIT_EVICTOR_S3_SECRET_KEY \
    RUSTFS_AUDIT_SUBSCRIBER_S3_ACCESS_KEY RUSTFS_AUDIT_SUBSCRIBER_S3_SECRET_KEY RUSTFS_PORTAL_AUDIT_S3_SECRET_KEY RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY; do
    export "${site}_${name}=synthetic-${name}"
  done
done

# render <roles dir> <fixture file> <out dir> [extra vars file]
# role_path is this checkout's portal role in every render: the portal template
# reads two data files beside the roles, and they are not part of the comparison.
render() {
  local extra=()
  if [ -n "${4:-}" ]; then extra=(-e "@$4"); fi
  OSS_ROLES_DIR="$1" OSS_OUT_DIR="$3" ANSIBLE_LOCALHOST_WARNING=false ANSIBLE_INVENTORY_UNPARSED_WARNING=false \
    ANSIBLE_FILTER_PLUGINS="$REPO/ops/ansible/filter_plugins" \
    ansible-playbook -i localhost, "$HERE/render.yml" -e "@$2" ${extra[@]+"${extra[@]}"} \
    -e "role_path=$REPO/ops/ansible/roles/goat-zenoh-portal" >"$3.log" 2>&1 \
    || { tail -30 "$3.log" >&2; fail "render failed: roles $1, fixture $2 (log above)"; }
}

mkdir -p "$WORK/base"
git -C "$REPO" archive "$BASE" ops/ansible/roles/audit-subscriber ops/ansible/roles/goat-zenoh-portal ops/ansible/roles/audit-fifo-evict \
  | tar -x -C "$WORK/base"

# 1. Selectors at their default: the same bytes as the base tree.
for site in site-tls site-plain; do
  render "$WORK/base/ops/ansible/roles" "$HERE/fixtures/$site.yml" "$WORK/out-base-$site"
  render "$REPO/ops/ansible/roles" "$HERE/fixtures/$site.yml" "$WORK/out-head-$site"
  if diff -r "$WORK/out-base-$site" "$WORK/out-head-$site" >"$WORK/diff-$site.txt"; then
    pass "$site: $(find "$WORK/out-head-$site" -type f | wc -l | tr -d ' ') rendered files are identical to $BASE"
  else
    cat "$WORK/diff-$site.txt" >&2
    fail "$site: a consumer renders differently from $BASE with the selectors at their default"
  fi
done

# 2. Selectors set to rustfs: each consumer reads the RustFS values.
render "$REPO/ops/ansible/roles" "$HERE/fixtures/site-tls.yml" "$WORK/out-rustfs" "$HERE/fixtures/rustfs-selected.yml"
R="$WORK/out-rustfs"
want() { grep -qF -- "$2" "$R/$1" || fail "rustfs selected: $1 does not contain: $2"; }
wantnot() { ! grep -qF -- "$2" "$R/$1" || fail "rustfs selected: $1 still contains: $2"; }
want audit-subscriber/docker-compose.yml 'AUDIT_SUBSCRIBER_S3_ENDPOINT: "https://rustfs.fixture-site.example.test:9010"'
want audit-subscriber/docker-compose.yml 'container_name: audit-subscriber-rustfs'
want audit-subscriber/docker-compose.yml '"/var/lib/goat-audit-subscriber-rustfs:/state"'
want audit-subscriber/docker-compose.yml '"9304:9303"'
want audit-subscriber/docker-compose.yml '"/var/log/goat-audit-tail-rustfs:/tail"'
want audit-subscriber/docker-compose.yml '"/etc/goat/storage-ca/ca.crt:/storage-ca/ca.crt:ro"'
want audit-subscriber/env 'AUDIT_SUBSCRIBER_S3_SECRET_KEY=synthetic-RUSTFS_AUDIT_SUBSCRIBER_S3_SECRET_KEY'
wantnot audit-subscriber/docker-compose.yml 'minio.fixture-site'
want goat-zenoh-portal/portal.env 'PORTAL_AUDIT_S3_ENDPOINT=https://rustfs.fixture-site.example.test:9010'
want goat-zenoh-portal/portal.env 'PORTAL_AUDIT_S3_SECRET_KEY=synthetic-RUSTFS_PORTAL_AUDIT_S3_SECRET_KEY'
want goat-zenoh-portal/docker-compose.yml '"/etc/goat/storage-ca/ca.crt:/storage-ca/ca.crt:ro"'
wantnot goat-zenoh-portal/portal.env 'minio.fixture-site'
want audit-fifo-evict/evictor.env 'https://goat-audit-evictor:synthetic-RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY@rustfs.fixture-site.example.test:9010'
want audit-fifo-evict/config.json '"quota_gib": 60'
want audit-fifo-evict/config.json '"ca_path": "/etc/goat/storage-ca/ca.crt"'
if diff -r "$WORK/out-head-site-tls" "$R" >/dev/null; then
  fail "rustfs selected renders the same bytes as minio selected: the comparison cannot fail"
fi
pass "rustfs selected: writer, portal and evictor render the RustFS endpoint, secret variables and the storage CA"
echo "object-store-selectors: PASS"
