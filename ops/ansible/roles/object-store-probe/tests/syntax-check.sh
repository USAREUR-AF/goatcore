#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Parse the object-store-probe role, render its templates for a site that runs
# MinIO alone, RustFS alone and both, and run the rendered configuration
# through the engine's own validation. No container and no store: the engine's
# behaviour is tested in tests/test_object_store_probe.py.
set -euo pipefail
cd "$(dirname "$0")"
if ! command -v ansible-playbook >/dev/null 2>&1; then
  echo "[object-store-probe/syntax-check] SKIP (ansible-playbook not on PATH)"
  exit 0
fi
ansible-playbook -i 'localhost,' -c local playbook.yml --syntax-check
ansible-playbook -i 'localhost,' -c local ../../../object-store-probe.yml --syntax-check -e target=localhost
WORK="$(mktemp -d -t object-store-probe-render-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
cat > "$WORK/render.yml" <<PLAY
- hosts: localhost
  connection: local
  gather_facts: false
  become: false
  vars_files: ["$PWD/../defaults/main.yml"]
  tasks:
    - ansible.builtin.file: {path: "{{ item }}", state: directory, mode: "0755"}
      loop: ["{{ out }}/textfile", "{{ out }}/state"]
    - ansible.builtin.template: {src: "$PWD/../templates/{{ item }}.j2", dest: "{{ out }}/{{ item }}", mode: "0644"}
      loop: ["goat-s3-probe.sh", "goat-s3-probe@.service", "goat-s3-probe@.timer"]
    - ansible.builtin.template: {src: "$PWD/../templates/config.json.j2", dest: "{{ out }}/{{ probe_store }}.json", mode: "0644"}
      loop: "{{ object_store_probe_stores }}"
      loop_control: {loop_var: probe_store}
    - ansible.builtin.template: {src: "$PWD/../templates/probe.env.j2", dest: "{{ out }}/{{ probe_store }}.env", mode: "0600"}
      loop: "{{ object_store_probe_stores }}"
      loop_control: {loop_var: probe_store}
    - ansible.builtin.copy: {content: "{{ object_store_probe_stores | join(' ') }}", dest: "{{ out }}/stores", mode: "0644"}
PLAY
: > "$WORK/ansible.cfg"
render() { # <out dir> <extra vars...>
  mkdir -p "$1"
  ANSIBLE_CONFIG="$WORK/ansible.cfg" ANSIBLE_LOCALHOST_WARNING=false ANSIBLE_INVENTORY_UNPARSED_WARNING=false \
    ansible-playbook -i 'localhost,' "$WORK/render.yml" -e "out=$1" -e '{"ansible_managed": "fixture"}' \
      -e site_id=fixture-site -e object_store_probe_secret=fixture-synthetic \
      -e "object_store_probe_textfile_dir=$1/textfile" -e "object_store_probe_dir=$1/state" "${@:2}" >"$1.log" 2>&1 \
    || { cat "$1.log"; echo "[object-store-probe/syntax-check] FAIL: templates did not render"; exit 1; }
}
fail() { echo "[object-store-probe/syntax-check] FAIL: $*"; exit 1; }
has() { grep -qF -- "$2" "$1" || fail "$1 lacks: $2"; }
hasnot() { ! grep -qF -- "$2" "$1" || fail "$1 contains: $2"; }
# The engine accepts what the role renders.
accepts() { python3 - "$1" <<'PY' || exit 1
import importlib.util, json, sys
spec = importlib.util.spec_from_file_location("probe", "../files/probe.py")
probe = importlib.util.module_from_spec(spec); spec.loader.exec_module(probe)
probe.validate(json.load(open(sys.argv[1])))
PY
}

# A site that has not started its move: MinIO alone, storage TLS on.
render "$WORK/minio" -e minio_tls_enabled=true -e minio_s3_endpoint=https://minio.fixture.test:9000 \
  -e '{"minio_audit_bucket_quota_gib": 520}'
[ "$(cat "$WORK/minio/stores")" = "minio" ] || fail "a site without RustFS must probe MinIO alone"
accepts "$WORK/minio/minio.json"
has "$WORK/minio/minio.json" '"store": "minio"'
has "$WORK/minio/minio.json" '"ca_path": "/etc/goat/storage-ca/ca.crt"'
has "$WORK/minio/minio.json" '"expect_quota": true'
has "$WORK/minio/minio.json" '"expect_retention_mode": "governance"'
has "$WORK/minio/minio.json" '"expect_retention_days": 30'
has "$WORK/minio/minio.json" '"usage_interval_seconds": 3600'
has "$WORK/minio/minio.env" 'MC_HOST_probe=https://goat-s3-probe:fixture-synthetic@minio.fixture.test:9000'
hasnot "$WORK/minio/minio.json" 'fixture-synthetic'

# The overlap of a move: both stores on one host, both probed.
render "$WORK/both" -e minio_tls_enabled=true -e minio_s3_endpoint=https://minio.fixture.test:9000 \
  -e rustfs_enabled=true -e rustfs_tls_enabled=true -e rustfs_s3_endpoint=https://rustfs.fixture.test:9010 \
  -e '{"rustfs_audit_bucket_quota_gib": 520, "rustfs_audit_retention_days": 30}'
[ "$(cat "$WORK/both/stores")" = "minio rustfs" ] || fail "during the overlap both stores must be probed"
accepts "$WORK/both/rustfs.json"
has "$WORK/both/rustfs.json" '"store": "rustfs"'
has "$WORK/both/rustfs.json" '"expect_quota": true'
has "$WORK/both/rustfs.env" 'MC_HOST_probe=https://goat-s3-probe:fixture-synthetic@rustfs.fixture.test:9010'
has "$WORK/both/minio.json" '"expect_quota": false'

# After retirement: RustFS alone.
render "$WORK/rustfs" -e minio_enabled=false -e rustfs_enabled=true -e rustfs_tls_enabled=true \
  -e rustfs_s3_endpoint=https://rustfs.fixture.test:9010
[ "$(cat "$WORK/rustfs/stores")" = "rustfs" ] || fail "after retirement RustFS alone must be probed"

# One timer per store, every minute, and a failed check is not a unit failure.
has "$WORK/both/goat-s3-probe@.timer" 'OnUnitActiveSec=1min'
has "$WORK/both/goat-s3-probe@.service" 'SuccessExitStatus=0 1'
has "$WORK/both/goat-s3-probe@.service" 'goat-s3-probe.sh %i'
bash -n "$WORK/both/goat-s3-probe.sh"
# Read-only, in the role too: no task and no template writes to a store.
if grep -rnE '\bmc (cp|rm|mb|rb|pipe|mirror|mv|admin)\b' ../tasks ../templates; then fail "a task or template uses a client verb that writes"; fi
echo "[object-store-probe/syntax-check] PASS (parse; rendered for MinIO alone, both stores, RustFS alone; engine accepts the configuration)"
