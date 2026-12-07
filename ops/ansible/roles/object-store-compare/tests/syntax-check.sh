#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Parse the object-store-compare role and object-store.yml, render the
# role's templates for a fixture site, and run the installed engine's own
# --check mode against them. No container and no store.
set -euo pipefail
cd "$(dirname "$0")"
if ! command -v ansible-playbook >/dev/null 2>&1; then
  echo "[object-store-compare/syntax-check] SKIP (ansible-playbook not on PATH)"
  exit 0
fi
ansible-playbook -i 'localhost,' -c local playbook.yml --syntax-check
ansible-playbook -i 'localhost,' -c local ../../../object-store.yml --syntax-check -e target=localhost

python3 -m py_compile ../files/object_store_compare_day.py
python3 -m py_compile ../../rustfs-cutover/files/audit_store_diff.py

WORK="$(mktemp -d -t object-store-compare-render-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/state"
# A stand-in for the engine this role copies from the sibling role, so
# check_mode's "is the engine installed" test has something to find.
cp ../../rustfs-cutover/files/audit_store_diff.py "$WORK/state/audit_store_diff.py"

cat > "$WORK/render.yml" <<PLAY
- hosts: localhost
  connection: local
  gather_facts: false
  become: false
  vars_files: ["$PWD/../defaults/main.yml"]
  tasks:
    - ansible.builtin.template: {src: "$PWD/../templates/config.json.j2", dest: "{{ out }}/config.json", mode: "0644"}
    - ansible.builtin.template: {src: "$PWD/../templates/object-store-compare.sh.j2", dest: "{{ out }}/object-store-compare.sh", mode: "0755"}
    - ansible.builtin.template: {src: "$PWD/../templates/object-store-compare.service.j2", dest: "{{ out }}/object-store-compare.service", mode: "0644"}
    - ansible.builtin.template: {src: "$PWD/../templates/object-store-compare.timer.j2", dest: "{{ out }}/object-store-compare.timer", mode: "0644"}
PLAY
: > "$WORK/ansible.cfg"
ANSIBLE_CONFIG="$WORK/ansible.cfg" ANSIBLE_LOCALHOST_WARNING=false ANSIBLE_INVENTORY_UNPARSED_WARNING=false \
  ansible-playbook -i 'localhost,' "$WORK/render.yml" -e "out=$WORK" -e '{"ansible_managed": "fixture"}' \
    -e site_id=fixture-site -e object_store_compare_dir="$WORK/state" \
    -e object_store_compare_record_dir="$WORK/record" \
    -e object_store_compare_cutover_record_path="$WORK/cutover/cutover.json" \
    -e object_store_compare_soak_path="$WORK/cutover/soak.jsonl" \
    -e rustfs_s3_endpoint=https://rustfs.fixture.test:9010 >"$WORK.log" 2>&1 \
  || { cat "$WORK.log"; echo "[object-store-compare/syntax-check] FAIL: templates did not render"; exit 1; }

fail() { echo "[object-store-compare/syntax-check] FAIL: $*"; exit 1; }
has() { grep -qF -- "$2" "$1" || fail "$1 lacks: $2"; }

python3 -c "import json; json.load(open('$WORK/config.json'))" || fail "config.json is not valid JSON"
has "$WORK/config.json" '"bucket": "audit-integrity"'
has "$WORK/config.json" '"site_id": "fixture-site"'
has "$WORK/object-store-compare.service" 'SuccessExitStatus=0'
has "$WORK/object-store-compare.timer" '[Timer]'
bash -n "$WORK/object-store-compare.sh"

# check_mode must pass with no cutover record on disk (nothing started yet is
# not a configuration failure) and with the stand-in engine present.
python3 ../files/object_store_compare_day.py --config "$WORK/config.json" --check \
  || fail "check mode did not pass against a well-formed configuration"

# Read-only: no task or template writes to a store.
if grep -rnE '\bmc (cp|rm|mb|rb|pipe|mirror|mv|admin)\b' ../tasks ../templates ../files/object_store_compare_day.py; then
  fail "a task, template or the engine uses a client verb that writes"
fi
echo "[object-store-compare/syntax-check] PASS"
