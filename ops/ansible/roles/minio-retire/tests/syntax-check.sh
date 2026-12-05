#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Parse the minio-retire role (ADR 1222). Its behaviour is tested with the
# cutover's stand-in host: roles/rustfs-cutover/tests/test-stages.sh.
set -euo pipefail
cd "$(dirname "$0")"
if ! command -v ansible-playbook >/dev/null 2>&1; then
  echo "[minio-retire/syntax-check] SKIP (ansible-playbook not on PATH)"
  exit 0
fi
for enabled in true false; do
  echo "[minio-retire/syntax-check] role fixture, rustfs_enabled=$enabled"
  ansible-playbook -i 'localhost,' -c local playbook.yml --syntax-check -e "rustfs_enabled=$enabled"
done
# The role never deletes the MinIO data directory: no task may remove a path
# built from the data root, and nothing may run rm.
if grep -nE 'minio_retire_data_root' ../tasks/*.yml | grep -vE 'du, -sb|debug|msg|data_directory|DATA LEFT|- "' ; then
  echo "[minio-retire/syntax-check] FAIL: a task other than the size read and the messages uses minio_retire_data_root"; exit 1
fi
if grep -nE '\[rm,|(^|[ "])rm -[a-zA-Z]|rmtree|find .* -delete' ../tasks/*.yml; then
  echo "[minio-retire/syntax-check] FAIL: the role runs rm"; exit 1
fi
echo "[minio-retire/syntax-check] PASS"
