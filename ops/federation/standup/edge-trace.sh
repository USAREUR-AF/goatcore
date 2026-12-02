#!/usr/bin/env bash
# Phase 14's edge half on a peering driven from two machines
# (docs/design/federation-two-drivers.md, "Each hand-off, filled in").
#
#   edge-trace.sh --peering <partner> --ids-file <ids.json> --out <file>
#                 [--edge-group <group>] [--repo <checkout>]
#
# The controller's phase 14 fired every probe (acceptance.sh with
# FED_ACCEPTANCE_TRACE=deferred) and wrote <work>/acceptance/ids.json: the ids its
# probes carry and the window it fired them in. The edge driver reaches our edge host
# and not our core. It runs this with that file, carried to it by sha256:
#
#   - our edge router's log is read where acceptance.sh reads it: FED_EDGE_LOG_OURS
#     when set (run here, as a value set by hand always runs), else derived from the
#     declarations by acceptance_surfaces.py and run on the edge host over ssh;
#   - edge_trace_filter.py --from-ids keeps only the lines that carry one of the ids,
#     inside the window widened by 5 minutes each side;
#   - <out> is written (goatbuilder.phase14-edge/v1) only once the whole log was read
#     and filtered. The controller decides from it (FED_EDGE_TRACE_FILE).
#
# Nothing else of the log leaves the edge. A log that cannot be read writes no file,
# so an unread log never reads as an edge that saw nothing.
#
# FED_SSH_KNOWN_HOSTS verifies the edge host's key, as in acceptance.sh.
# Exit status: 0 written, 2 refused (bad arguments, an ids file that is not one, a
# log that cannot be derived or read).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
usage() {
  echo "usage: edge-trace.sh --peering <partner> --ids-file <ids.json> --out <file> [--edge-group <group>] [--repo <checkout>]" >&2
  exit 2
}
PEERING=""; IDS=""; OUT=""; EDGE_GROUP="${FED_EDGE_GROUP:-}"; REPO=""
while [ $# -gt 0 ]; do
  case "$1" in
    --peering) [ $# -ge 2 ] || usage; PEERING="$2"; shift 2 ;;
    --ids-file) [ $# -ge 2 ] || usage; IDS="$2"; shift 2 ;;
    --out) [ $# -ge 2 ] || usage; OUT="$2"; shift 2 ;;
    --edge-group) [ $# -ge 2 ] || usage; EDGE_GROUP="$2"; shift 2 ;;
    --repo) [ $# -ge 2 ] || usage; REPO="$2"; shift 2 ;;
    *) usage ;;
  esac
done
[ -n "$PEERING" ] && [ -n "$IDS" ] && [ -n "$OUT" ] || usage

# The ids file first: a bad one reads no log.
if ! python3 "$HERE/edge_trace_filter.py" --from-ids "$IDS" < /dev/null > /dev/null; then
  echo "edge-trace: the ids file $IDS is refused (above); no log was read" >&2
  exit 2
fi

EDGE_LOG_VIA=""
if [ -z "${FED_EDGE_LOG_OURS:-}" ]; then
  set -- --peering "$PEERING"
  [ -n "$EDGE_GROUP" ] && set -- "$@" --edge-group "$EDGE_GROUP"
  [ -n "$REPO" ] && set -- "$@" --repo "$REPO"
  surfaces="$(python3 "$HERE/acceptance_surfaces.py" "$@")" || exit 2
  # Only the two assignments this half needs, each a shell-quoted value.
  while IFS= read -r line; do
    case "$line" in
      FED_EDGE_LOG_OURS=*|EDGE_LOG_VIA=*) eval "$line" ;;
    esac
  done <<EOF
$surfaces
EOF
fi
if [ -z "${FED_EDGE_LOG_OURS:-}" ]; then
  echo "edge-trace: our edge router's log could not be derived from the declarations (above): set FED_EDGE_LOG_OURS to the command that prints it, then run the same command again" >&2
  exit 2
fi

mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"
RAW="$(mktemp "$(dirname "$OUT")/.edge-log.XXXXXX")"
TMP="$(mktemp "$(dirname "$OUT")/.edge-trace.XXXXXX")"
trap 'rm -f "$RAW" "$TMP"' EXIT

if [ -n "${FED_SSH_KNOWN_HOSTS:-}" ]; then
  OPTS=(-o StrictHostKeyChecking=yes -o "UserKnownHostsFile=$FED_SSH_KNOWN_HOSTS")
else
  OPTS=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null)
fi
# A router that logs to stderr: `docker logs` gives both streams, and both are read.
rc=0
if [ -n "$EDGE_LOG_VIA" ]; then
  timeout 120 ssh "${OPTS[@]}" "$EDGE_LOG_VIA" "$FED_EDGE_LOG_OURS" > "$RAW" 2>&1 || rc=$?
  where="on $EDGE_LOG_VIA"
else
  timeout 120 bash -c "$FED_EDGE_LOG_OURS" > "$RAW" 2>&1 || rc=$?
  where="here"
fi
if [ "$rc" -ne 0 ]; then
  echo "edge-trace: our edge router's log could not be read $where: '$FED_EDGE_LOG_OURS' exited $rc. No file was written" >&2
  exit 2
fi
python3 "$HERE/edge_trace_filter.py" --from-ids "$IDS" < "$RAW" > "$TMP" || exit 2
mv "$TMP" "$OUT"
kept="$(python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["lines"]))' "$OUT")"
echo "edge-trace: $kept line(s) of our edge router's log carry this run's ids; written to $OUT"
