#!/usr/bin/env bash
# spock-exporter-queries-check.sh — on one host, fail when a running
# postgres-exporter has loaded custom queries that call a Spock function.
#
# PUBLIC's EXECUTE on Spock's routines is revoked by spock-mesh-wire.yml
# (docs/design/spock-mesh-peering.md, "Who may call Spock's functions"); an
# exporter still running the older queries (spock.sub_show_status()) then fails
# every scrape. Run this on every host of the goatnet after the new queries are
# copied and the exporter restarted, and before the revoke: a host the copy
# missed fails here, by name.
#
# The file is read inside the container (docker exec), from the path its
# PG_EXPORTER_EXTEND_QUERY_PATH names: a file bind mount keeps the file the
# container started with until it restarts, so a copied file with no restart
# fails too. Comment lines and metric descriptions are not SQL and are skipped.
#
# usage (on the host, as root): spock-exporter-queries-check.sh
#   from a deploy tree: ansible <hosts> -b -m script -a ops/scripts/spock-exporter-queries-check.sh
set -euo pipefail

H="$(hostname)"
bad=0 seen=0
# Config.Image keeps the reference the container was created from; docker ps
# can show a bare image id once a tag moves.
for c in $(docker ps -q | xargs -r docker inspect -f '{{.Name}} {{.Config.Image}}' | awk '$2 ~ /postgres-exporter/ {sub(/^\//, "", $1); print $1}'); do
  seen=$((seen + 1))
  path="$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$c" | sed -n 's/^PG_EXPORTER_EXTEND_QUERY_PATH=//p')"
  if [ -z "$path" ]; then
    echo "$H $c: no custom queries, nothing calls Spock"; continue
  fi
  if ! body="$(docker exec "$c" cat "$path")"; then
    echo "$H $c: cannot read $path in the container"; bad=1; continue
  fi
  calls="$(printf '%s\n' "$body" | grep -vE '^[[:space:]]*(#|description:)' | grep -oE 'spock\.[a-z_]+[[:space:]]*\(' | sort -u | tr -d ' (' | paste -sd, - || true)"
  if [ -n "$calls" ]; then
    echo "$H $c: $path calls $calls; copy the new queries and restart $c before the revoke"; bad=1
  else
    echo "$H $c: $path calls no Spock function"
  fi
done
[ "$seen" -gt 0 ] || echo "$H: no postgres-exporter running, nothing to check"
exit "$bad"
