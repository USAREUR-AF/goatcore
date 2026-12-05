#!/usr/bin/env bash
# lib/edge-evidence.sh: run ON an edge host, after a phase whose edge result reads that host's
# partner-facing listener (phase 12, ops/ansible/tasks/peering-edge-router-result.yml):
#
#   docker exec -i <edge host> bash -s -- <partner> < lib/edge-evidence.sh
#
# It prints five readings, each under its own heading, and always exits 0: it is a record for
# the person reading a run, not a check.
#   1. ip -br addr
#   2. ss -ltnp: which process holds which listening port
#   3. the edge router's last 40 log lines
#   4. the listen endpoints in the router's configuration
#   5. openssl s_client's stderr and exit at the address the edge result's read uses (the
#      listen endpoint's address, 127.0.0.1 for 0.0.0.0, and its port), then the sha256 of
#      the leaf that read gives (empty input's sha256 when no certificate came)
# $2 is the configuration's root, /etc on an edge host (the harness test passes its own).
set -u
them="${1:?the partner sovereign}"
etc="${2:-/etc}"
stack="goat-zenoh-edge-$them"
cfg="$etc/$stack/config.json5"

echo "== ip -br addr"
ip -br addr 2>&1
echo "== ss -ltnp"
ss -ltnp 2>&1
echo "== docker logs --tail 40 $stack"
docker logs --tail 40 "$stack" 2>&1
echo "== listen endpoints in $cfg"
ep=""
if [ -f "$cfg" ]; then
  # The block from "  listen: {" to its closing "  },", as templates/config.json5.j2 writes it.
  ep="$(sed -n '/^  listen: {/,/^  },/p' "$cfg" | grep -o '"tls/[^"]*"' | tr -d '"')"
fi
if [ -z "$ep" ]; then
  echo "no listen endpoint in $cfg: no handshake made"
  exit 0
fi
echo "$ep"
hp="$(printf '%s\n' "$ep" | head -1)"
hp="${hp#tls/}"
addr="${hp%:*}"
port="${hp##*:}"
case "$addr" in 0.0.0.0|'') addr=127.0.0.1 ;; esac
echo "== openssl s_client -connect $addr:$port (stderr, then its exit)"
timeout 15 openssl s_client -connect "$addr:$port" </dev/null 2>&1 >/dev/null
echo "rc=$?"
echo "== the leaf that read gives, sha256 of its DER"
{ timeout 15 openssl s_client -connect "$addr:$port" </dev/null 2>/dev/null || true; } \
  | openssl x509 -outform DER 2>/dev/null | sha256sum | cut -d' ' -f1
exit 0
