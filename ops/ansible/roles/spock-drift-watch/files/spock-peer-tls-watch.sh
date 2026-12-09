#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# spock-peer-tls-watch.sh: report, for node_exporter, whether each Spock peer's
# server still verifies against the bundle file this host holds for its site,
# and how many days each CA in those files has left.
#
# Each site runs its own SPIRE CA and the bundle files under
# SPOCK_DRIFT_BUNDLE_DIR are copies a playbook run wrote
# (ops/ansible/tasks/spock-peer-bundles.yml). A peer site's CA rotates on its
# own schedule; when it signs with a CA this host's copy lacks, every
# verify-full DSN to that site stops connecting. This check finds that first:
#   spock_peer_tls_verified{site,peer,bundle_site}   1 when a TLS handshake to
#       the peer (STARTTLS postgres, its tls_name, verify-full against
#       <bundle dir>/<bundle_site>.pem) succeeds, else 0
#   spock_peer_bundle_ca_days_left{site,bundle_site,ca}   days until each CA
#       certificate in a bundle file expires (ca: first 16 hex digits of its
#       SHA-256 fingerprint)
#   spock_peer_bundle_newest_ca_days_left{site,bundle_site}   the largest of
#       those per file: the time left before a run must copy a newer bundle
#   spock_peer_tls_watch_last_run_seconds{site}
# The handshake sends no password and no client certificate.
#
# Inputs, from /etc/spock-drift-watch.env (or $SPOCK_DRIFT_ENV_FILE):
#   SPOCK_DRIFT_SITE, SPOCK_DRIFT_PEERS (peers with tls_name and bundle_site
#   are checked), SPOCK_DRIFT_BUNDLE_DIR, SPOCK_TLS_TEXTFILE.
# Exit: 0 when the file was written, 1 on a configuration error. A peer that
# fails the handshake is a metric, not an exit status.

set -euo pipefail

ENV_FILE="${SPOCK_DRIFT_ENV_FILE:-/etc/spock-drift-watch.env}"
if [[ ! -r "$ENV_FILE" ]]; then
  echo "spock-peer-tls-watch: $ENV_FILE not readable" >&2
  exit 1
fi
# shellcheck disable=SC1090
source "$ENV_FILE"
: "${SPOCK_DRIFT_SITE:?missing}"
: "${SPOCK_DRIFT_PEERS:?missing}"
: "${SPOCK_DRIFT_BUNDLE_DIR:?missing}"
: "${SPOCK_TLS_TEXTFILE:?missing}"
for tool in openssl jq python3; do
  command -v "$tool" >/dev/null 2>&1 || { echo "spock-peer-tls-watch: $tool not on PATH" >&2; exit 1; }
done

W=$(mktemp -d -t spock-peer-tls-XXXXXX)
trap 'rm -rf "$W"' EXIT
OUT="$W/out.prom"
emit() { printf '%s\n' "$*" >>"$OUT"; }
label() { local v="${1//\\/\\\\}"; v="${v//\"/\\\"}"; printf '%s' "$v"; }
SITE=$(label "$SPOCK_DRIFT_SITE")

emit "# HELP spock_peer_tls_verified 1 when a TLS handshake to the peer verifies its certificate for tls_name against this host's bundle file for its site, 0 when it does not."
emit "# TYPE spock_peer_tls_verified gauge"
emit "# HELP spock_peer_bundle_ca_days_left Days until a CA certificate in this host's bundle file for a site expires."
emit "# TYPE spock_peer_bundle_ca_days_left gauge"
emit "# HELP spock_peer_bundle_newest_ca_days_left Days left on the newest CA certificate in this host's bundle file for a site."
emit "# TYPE spock_peer_bundle_newest_ca_days_left gauge"
emit "# HELP spock_peer_tls_watch_last_run_seconds Unix epoch of the last run."
emit "# TYPE spock_peer_tls_watch_last_run_seconds gauge"

n=$(jq 'length' <<<"$SPOCK_DRIFT_PEERS")
for ((i = 0; i < n; i++)); do
  peer=$(jq -c ".[$i]" <<<"$SPOCK_DRIFT_PEERS")
  tls_name=$(jq -r '.tls_name // ""' <<<"$peer")
  bundle_site=$(jq -r '.bundle_site // ""' <<<"$peer")
  [[ -z "$tls_name" && -z "$bundle_site" ]] && continue
  name=$(jq -r '.name' <<<"$peer")
  host=$(jq -r '.host' <<<"$peer")
  port=$(jq -r '.port' <<<"$peer")
  bundle="$SPOCK_DRIFT_BUNDLE_DIR/$bundle_site.pem"
  ok=0
  if [[ -n "$tls_name" && -n "$bundle_site" && -r "$bundle" ]]; then
    case "$host" in *:*) target="[$host]:$port" ;; *) target="$host:$port" ;; esac
    # The verdict is s_client's report, not its exit status, which also counts
    # how the server closed the socket after the handshake. With
    # -verify_return_error a failed verification ends the handshake before
    # these lines are printed.
    timeout 20 openssl s_client -starttls postgres -connect "$target" -servername "$tls_name" \
      -verify_hostname "$tls_name" -CAfile "$bundle" -verify_return_error -brief \
      </dev/null >"$W/s_client.log" 2>&1 || true
    if grep -qx 'Verification: OK' "$W/s_client.log" && grep -qxF "Verified peername: $tls_name" "$W/s_client.log"; then
      ok=1
    else
      echo "spock-peer-tls-watch: $name ($target as $tls_name, $bundle): $(grep -m1 -i 'verify\|error' "$W/s_client.log" || echo 'handshake failed')" >&2
    fi
  else
    echo "spock-peer-tls-watch: peer $name needs tls_name, bundle_site and a readable $bundle" >&2
  fi
  emit "spock_peer_tls_verified{site=\"$SITE\",peer=\"$(label "$name")\",bundle_site=\"$(label "$bundle_site")\"} $ok"
done

shopt -s nullglob
for bundle in "$SPOCK_DRIFT_BUNDLE_DIR"/*.pem; do
  bsite=$(label "$(basename "$bundle" .pem)")
  rm -f "$W"/ca-*.pem
  awk -v d="$W" '/-----BEGIN CERTIFICATE-----/ {n++; f = sprintf("%s/ca-%03d.pem", d, n)} f {print > f} /-----END CERTIFICATE-----/ {close(f); f = ""}' "$bundle"
  newest=""
  for ca in "$W"/ca-*.pem; do
    end=$(openssl x509 -in "$ca" -noout -enddate 2>/dev/null) || { echo "spock-peer-tls-watch: $bundle holds a certificate openssl cannot read" >&2; continue; }
    fp=$(openssl x509 -in "$ca" -noout -fingerprint -sha256 | sed 's/^.*=//; s/://g' | cut -c1-16)
    days=$(python3 -c 'import calendar, sys, time
t = calendar.timegm(time.strptime(sys.argv[1].split("=", 1)[1].replace("  ", " "), "%b %d %H:%M:%S %Y GMT"))
print(int((t - time.time()) // 86400))' "$end")
    emit "spock_peer_bundle_ca_days_left{site=\"$SITE\",bundle_site=\"$bsite\",ca=\"$fp\"} $days"
    if [[ -z "$newest" || "$days" -gt "$newest" ]]; then newest=$days; fi
  done
  [[ -n "$newest" ]] && emit "spock_peer_bundle_newest_ca_days_left{site=\"$SITE\",bundle_site=\"$bsite\"} $newest"
done

emit "spock_peer_tls_watch_last_run_seconds{site=\"$SITE\"} $(date +%s)"
install -m 0644 "$OUT" "$SPOCK_TLS_TEXTFILE"
