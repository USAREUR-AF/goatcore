#!/usr/bin/env bash
# ory-admin-guard-check.sh: check, on one management host that runs Ory, that
# the Kratos and Hydra admin APIs are reachable only on their two paths
# (docs/design/identity-access-and-onboarding-reference.md 2.10). Run as root,
# e.g. `ansible <group> -b -m script -a roles/ory-admin-guard/files/ory-admin-guard-check.sh`
# from ops/ansible. Prints PASS and exits 0, or names the first failed check
# and exits 1.
set -euo pipefail

fail() { echo "ory-admin-guard-check: FAIL: $*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || fail "run as root"

nft list table bridge ory_admin_guard >/dev/null 2>&1 || fail "nftables table bridge ory_admin_guard is not loaded"
nft list table inet ory_admin_guard >/dev/null 2>&1 || fail "nftables table inet ory_admin_guard is not loaded"
[ "$(docker network inspect -f '{{.Internal}}' ory-admin 2>/dev/null)" = true ] \
  || fail "docker network ory-admin is missing or not internal"

# The two paths that must answer.
curl -fsm3 -o /dev/null http://127.0.0.1:4434/admin/health/ready || fail "127.0.0.1:4434 (Kratos admin) does not answer"
curl -fsm3 -o /dev/null http://127.0.0.1:4445/health/ready || fail "127.0.0.1:4445 (Hydra admin) does not answer"
docker exec selfservice-ui wget -q -T3 -O /dev/null http://kratos-admin:4434/admin/health/ready \
  || fail "selfservice-ui does not reach kratos-admin:4434 on ory-admin"
docker exec selfservice-ui wget -q -T3 -O /dev/null http://hydra-admin:4445/health/ready \
  || fail "selfservice-ui does not reach hydra-admin:4445 on ory-admin"

# The paths that must be refused: each admin port at the service's mgmt address,
# from a container on mgmt (selfservice-ui is on both networks; this dial
# crosses the mgmt bridge) and from a non-root host process.
mgmt_ip() {   # <compose service>
  local name
  name="$(docker ps --filter "label=com.docker.compose.service=$1" --format '{{.Names}}' | head -1)"
  [ -n "$name" ] || fail "no running container for compose service $1"
  docker inspect -f '{{with index .NetworkSettings.Networks "mgmt"}}{{.IPAddress}}{{end}}' "$name"
}
for pair in kratos:4434:/admin/health/ready hydra:4445:/health/ready; do
  svc="${pair%%:*}"; rest="${pair#*:}"; port="${rest%%:*}"; path="${rest#*:}"
  ip="$(mgmt_ip "$svc")"
  [ -n "$ip" ] || fail "$svc has no address on mgmt"
  if docker exec selfservice-ui wget -q -T3 -O /dev/null "http://$ip:$port$path" 2>/dev/null; then
    fail "selfservice-ui reached $svc at its mgmt address $ip:$port across the mgmt bridge"
  fi
  if runuser -u nobody -- curl -sm3 -o /dev/null "http://$ip:$port$path"; then
    fail "a non-root host process (nobody) reached $svc at $ip:$port"
  fi
done

echo "ory-admin-guard-check: PASS"
