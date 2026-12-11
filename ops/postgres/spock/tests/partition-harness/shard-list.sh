#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# shard-list.sh i/n — the scenarios shard i of n runs in partition-harness.yml,
# one name per line, for run.sh to take as named scenarios.
#
# Every n-th scenario file in run.sh's order, starting at the i-th (0-based),
# as run.sh's own HARNESS_SHARD, except that shard 0 hands every sixth of its
# scenarios to the other shards in turn (1, 2, ... n-1, 1, ...): shard 0 also
# runs the checks that are not scenarios (about 4 of its minutes).
# test-shards.sh proves the shards take each scenario exactly once.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
usage() { echo "usage: $0 i/n, with 0 <= i < n" >&2; exit 2; }
[[ "${1:-}" =~ ^([0-9]+)/([1-9][0-9]*)$ ]] || usage
i="${BASH_REMATCH[1]}"; n="${BASH_REMATCH[2]}"
(( i < n )) || usage
all=()
while IFS= read -r f; do all+=("$f"); done < <(env -u HARNESS_SHARD HARNESS_LIST=1 "$HERE/run.sh")
(( ${#all[@]} > 0 )) || { echo "shard-list: run.sh lists no scenarios" >&2; exit 1; }
taken0=0
handed=0
for k in "${!all[@]}"; do
  s=$(( k % n ))
  if (( s == 0 && n > 1 )); then
    taken0=$(( taken0 + 1 ))
    if (( taken0 % 6 == 0 )); then
      s=$(( 1 + handed % (n - 1) ))
      handed=$(( handed + 1 ))
    fi
  fi
  if (( s == i )); then
    f="${all[$k]##*/}"
    echo "${f%.sh}"
  fi
done
