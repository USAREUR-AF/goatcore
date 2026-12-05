#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Parse the rustfs role with RustFS on and off, and render its compose project
# with native TLS on and off (no container: test-fixture.sh starts the store).
set -euo pipefail
cd "$(dirname "$0")"
if ! command -v ansible-playbook >/dev/null 2>&1; then
  echo "[rustfs/syntax-check] SKIP (ansible-playbook not on PATH)"
  exit 0
fi
for enabled in true false; do
  echo "[rustfs/syntax-check] role fixture, rustfs_enabled=$enabled"
  ansible-playbook -i 'localhost,' -c local playbook.yml --syntax-check -e "rustfs_enabled=$enabled"
done
WORK="$(mktemp -d -t rustfs-role-render-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
cat > "$WORK/render.yml" <<PLAY
- hosts: localhost
  connection: local
  gather_facts: false
  become: false
  vars_files: ["$PWD/../defaults/main.yml"]
  tasks:
    - ansible.builtin.template: {src: "$PWD/../templates/{{ item }}.j2", dest: "{{ out }}/{{ item }}", mode: "0600"}
      loop: [docker-compose.yml, env]
PLAY
: > "$WORK/ansible.cfg"
render() { # <out dir> <extra vars...>
  mkdir -p "$1"
  ANSIBLE_CONFIG="$WORK/ansible.cfg" ANSIBLE_LOCALHOST_WARNING=false ANSIBLE_INVENTORY_UNPARSED_WARNING=false RUSTFS_ROOT_USER=fixture-root RUSTFS_ROOT_PASSWORD=fixture-synthetic \
    ansible-playbook -i 'localhost,' "$WORK/render.yml" -e "out=$1" -e '{"ansible_date_time": {"iso8601": "fixture"}}' "${@:2}" >"$1.log" 2>&1 \
    || { cat "$1.log"; echo "[rustfs/syntax-check] FAIL: templates did not render"; exit 1; }
}
has() { grep -qF -- "$2" "$1" || { echo "[rustfs/syntax-check] FAIL: $1 lacks: $2"; exit 1; }; }
hasnot() { ! grep -qF -- "$2" "$1" || { echo "[rustfs/syntax-check] FAIL: $1 contains: $2"; exit 1; }; }

render "$WORK/plain"
hasnot "$WORK/plain/docker-compose.yml" "RUSTFS_TLS_PATH"
has "$WORK/plain/docker-compose.yml" 'test: ["CMD", "wget", "-q", "--spider", "http://127.0.0.1:9010/health"]'
has "$WORK/plain/env" "RUSTFS_MC_URL=http://fixture-root:fixture-synthetic@rustfs:9010"

render "$WORK/tls" -e rustfs_tls_enabled=true -e rustfs_service_host=rustfs.fixture.test
has "$WORK/tls/docker-compose.yml" 'RUSTFS_TLS_PATH: "/certs"'
has "$WORK/tls/docker-compose.yml" "/etc/rustfs/tls:/certs:ro"
has "$WORK/tls/docker-compose.yml" '"--resolve", "rustfs.fixture.test:9010:127.0.0.1"'
has "$WORK/tls/docker-compose.yml" '"https://rustfs.fixture.test:9010/health"'
has "$WORK/tls/docker-compose.yml" 'aliases: ["rustfs.fixture.test"]'
has "$WORK/tls/docker-compose.yml" "/etc/goat/storage-ca/ca.crt:/etc/ssl/certs/goat-storage-root.pem:ro"
has "$WORK/tls/env" "RUSTFS_MC_URL=https://fixture-root:fixture-synthetic@rustfs.fixture.test:9010"
hasnot "$WORK/tls/docker-compose.yml" "http://127.0.0.1"
# The file names RustFS reads, in the staging tasks.
has ../tasks/tls.yml "rustfs_cert.pem"
has ../tasks/tls.yml "rustfs_key.pem"
echo "[rustfs/syntax-check] PASS (parse on and off; compose rendered with TLS off and on)"
