#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Parse the rustfs-cutover role and the plays of the object store migration
# (ADR 1222), with RustFS on and off. The behaviour of the stages is tested by
# test-stages.sh (workflow rustfs-role-fixture).
set -euo pipefail
cd "$(dirname "$0")"
if ! command -v ansible-playbook >/dev/null 2>&1; then
  echo "[rustfs-cutover/syntax-check] SKIP (ansible-playbook not on PATH)"
  exit 0
fi
for enabled in true false; do
  echo "[rustfs-cutover/syntax-check] role fixture, rustfs_enabled=$enabled"
  ansible-playbook -i 'localhost,' -c local playbook.yml --syntax-check -e "rustfs_enabled=$enabled"
done
# The plays themselves, from ops/ansible so that their task and role paths resolve.
cd ../../..
for play in rustfs-bootstrap.yml rustfs-cutover.yml minio-retire.yml; do
  for enabled in true false; do
    echo "[rustfs-cutover/syntax-check] $play, rustfs_enabled=$enabled"
    ansible-playbook -i 'localhost,' -c local "$play" --syntax-check -e target=localhost -e "rustfs_enabled=$enabled"
  done
done
for tag in preflight second-writer overlap readers stop-first-writer consolidate record status rollback return soak; do
  ansible-playbook -i 'localhost,' -c local rustfs-cutover.yml --list-tasks --tags "$tag" -e target=localhost 2>/dev/null | grep -q "TAGS: \[.*$tag" \
    || { echo "[rustfs-cutover/syntax-check] FAIL: rustfs-cutover.yml has no task under --tags $tag"; exit 1; }
done
# A run with no tags must not reach the rollback, the return, the status entry or the soak check.
if ansible-playbook -i 'localhost,' -c local rustfs-cutover.yml --list-tasks -e target=localhost 2>/dev/null | grep -qE 'rollback \||return \||status \||soak \|'; then
  echo "[rustfs-cutover/syntax-check] FAIL: a run with no tags lists rollback, return, status or soak tasks"; exit 1
fi
# The status entry reads only: none of its tasks may write the journal, the record or the ledger.
if ansible-playbook -i 'localhost,' -c local rustfs-cutover.yml --list-tasks --tags status -e target=localhost 2>/dev/null | grep -qE 'journal \| one line|record \| write|ledger'; then
  echo "[rustfs-cutover/syntax-check] FAIL: --tags status lists a task that writes"; exit 1
fi
# Every stage is wrapped by the journal and by stop.yml, which prints the rollback.
for stage in preflight second-writer overlap readers stop-first-writer consolidate record rollback return soak; do
  grep -q "cutover_stop_stage: $stage\$" roles/rustfs-cutover/tasks/main.yml \
    || { echo "[rustfs-cutover/syntax-check] FAIL: stage $stage has no stop.yml rescue in tasks/main.yml"; exit 1; }
done
# The rollback text is built in one place. No task writes its own.
if grep -nE -- '--tags (rollback|return)[^`]' roles/rustfs-cutover/tasks/*.yml roles/minio-retire/tasks/*.yml | grep -E 'ansible-playbook|ansible-preflight'; then
  echo "[rustfs-cutover/syntax-check] FAIL: a task spells out a rollback command; object_store_cutover_rollback builds it"; exit 1
fi
# The return and the comparison never ask a store to delete or overwrite.
if grep -nE '(mc-init|"mc"|, mc,).*(, rm,|, rb,|--force|mirror|--overwrite)|"(rm|rb|mirror)"' roles/rustfs-cutover/tasks/return.yml roles/rustfs-cutover/tasks/readers-back.yml roles/rustfs-cutover/tasks/store-diff.yml roles/rustfs-cutover/files/audit_store_diff.py; then
  echo "[rustfs-cutover/syntax-check] FAIL: the return or the comparison runs a delete"; exit 1
fi
echo "[rustfs-cutover/syntax-check] PASS"
