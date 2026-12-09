#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if command -v ansible-playbook >/dev/null 2>&1; then
  echo "[ory-admin-guard/syntax-check] ansible-playbook --syntax-check"
  ansible-playbook -i 'localhost,' -c local playbook.yml --syntax-check
else
  echo "[ory-admin-guard/syntax-check] SKIP syntax check (ansible-playbook not on PATH)"
fi
python3 test_render.py
echo "[ory-admin-guard/syntax-check] PASS"
