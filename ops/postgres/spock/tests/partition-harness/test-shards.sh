#!/usr/bin/env bash
# The shards of run.sh (HARNESS_SHARD=i/n) take every scenario exactly once
# between them, for the shard count CI uses and for others; and the scenarios
# that declare themselves cut only (CUT_ONLY) are listed with their reason,
# which a delay run reports as not run. No containers.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
fails=0
ok() { echo "  ok    $*"; }
bad() { echo "  FAIL  $*"; fails=$((fails + 1)); }
all="$(cd "$HERE" && printf '%s\n' scenarios/*.sh | sort)"
total="$(printf '%s\n' "$all" | wc -l | tr -d ' ')"
if [[ "$(HARNESS_LIST=1 "$HERE/run.sh" | sort)" == "$all" ]]; then ok "no shard: all $total scenarios"; else bad "no shard does not list every scenario"; fi
for n in 1 2 3 4 7; do
  got="$(for ((i = 0; i < n; i++)); do HARNESS_SHARD="$i/$n" HARNESS_LIST=1 "$HERE/run.sh"; done | sort)"
  if [[ "$got" == "$all" ]]; then ok "$n shard(s): each of $total scenarios exactly once"; else bad "$n shard(s): the union is not every scenario exactly once"; fi
done
# shard-list.sh, the split partition-harness.yml runs: every scenario exactly
# once, and shard 0, which also runs the checks that are not scenarios, takes
# the fewest of CI's four shards, the scenarios it hands on going to the
# other three in turn (no shard more than one over another).
names="$(sed 's#^scenarios/##; s#\.sh$##' <<< "$all")"
for n in 1 2 3 4 7; do
  got="$(for ((i = 0; i < n; i++)); do "$HERE/shard-list.sh" "$i/$n"; done | sort)"
  if [[ "$got" == "$names" ]]; then ok "shard-list.sh, $n shard(s): each of $total scenarios exactly once"; else bad "shard-list.sh, $n shard(s): the union is not every scenario exactly once"; fi
done
c=()
for i in 0 1 2 3; do c+=("$("$HERE/shard-list.sh" "$i/4" | wc -l | tr -d ' ')"); done
if (( c[0] < c[1] && c[0] < c[2] && c[0] < c[3] )); then ok "shard-list.sh, 4 shards: shard 0 takes the fewest (${c[0]}, against ${c[1]}, ${c[2]} and ${c[3]})"; else bad "shard-list.sh, 4 shards: shard 0 takes ${c[0]}, not fewer than ${c[1]}, ${c[2]} and ${c[3]}"; fi
base=(); extra=()
for i in 0 1 2 3; do base+=("$(HARNESS_SHARD="$i/4" HARNESS_LIST=1 "$HERE/run.sh" | wc -l | tr -d ' ')"); extra+=($(( c[i] - base[i] ))); done
handed=$(( base[0] - c[0] ))
lo="$(printf '%s\n' "${extra[@]:1}" | sort -n | head -1)"; hi="$(printf '%s\n' "${extra[@]:1}" | sort -n | tail -1)"
if (( handed > 0 && extra[1] + extra[2] + extra[3] == handed && lo >= 0 && hi - lo <= 1 )); then ok "shard-list.sh, 4 shards: the $handed shard 0 hands on go to shards 1-3 in turn (${extra[1]}, ${extra[2]}, ${extra[3]})"; else bad "shard-list.sh, 4 shards: shard 0 hands on $handed, taken by shards 1-3 as ${extra[1]}, ${extra[2]}, ${extra[3]}"; fi
for wrong in 3/3 x/2 1 2/0 -1/2 ""; do
  if "$HERE/shard-list.sh" "$wrong" >/dev/null 2>&1; then bad "shard-list.sh '$wrong' accepted"; else ok "shard-list.sh '$wrong' refused"; fi
done
if [[ "$(HARNESS_LIST=1 "$HERE/run.sh" netbird-c1-setup-key-both-sides)" == "scenarios/netbird-c1-setup-key-both-sides.sh" ]]; then ok "a named scenario is the selection"; else bad "a named scenario is not the selection"; fi
cut_only="$(HARNESS_CUT_ONLY=1 "$HERE/run.sh")"
# No scenario declares CUT_ONLY today, so run.sh's reader is checked on two
# scenario files of its own: one that declares it and one that does not.
eval "$(grep '^cut_only_reason()' "$HERE/run.sh")"
fixture="$(mktemp -d)"; trap 'rm -rf "$fixture"' EXIT
printf '%s\n' "# a scenario" "CUT_ONLY='needs the sites unable to replicate'" "EXPECT=''" > "$fixture/cut.sh"
printf '%s\n' "# a scenario" "EXPECT=''" > "$fixture/both.sh"
if [[ "$(cut_only_reason "$fixture/cut.sh")" == "needs the sites unable to replicate" ]]; then ok "a CUT_ONLY line is read with its reason"; else bad "a CUT_ONLY line is not read with its reason"; fi
if [[ -z "$(cut_only_reason "$fixture/both.sh")" ]]; then ok "a scenario without a CUT_ONLY line has no reason"; else bad "a scenario without a CUT_ONLY line has a reason"; fi
if [[ -z "$(HARNESS_CUT_ONLY=1 "$HERE/run.sh" console-x10-lease-reaper-owner-only)" ]]; then ok "console-x10-lease-reaper-owner-only runs inside the delay (not cut only)"; else bad "console-x10-lease-reaper-owner-only is listed as cut only"; fi
if grep -q '^netbird-c1-setup-key-both-sides' <<< "$cut_only"; then bad "netbird-c1-setup-key-both-sides listed as cut only"; else ok "a scenario without CUT_ONLY is not listed as cut only"; fi
if [[ -z "$(awk -F'\t' 'NF != 2 || $2 == ""' <<< "$cut_only")" ]]; then ok "every cut-only scenario gives a reason"; else bad "a cut-only scenario gives no reason"; fi
for wrong in 3/3 x/2 1 2/0 -1/2; do
  if HARNESS_SHARD="$wrong" HARNESS_LIST=1 "$HERE/run.sh" >/dev/null 2>&1; then bad "HARNESS_SHARD=$wrong accepted"; else ok "HARNESS_SHARD=$wrong refused"; fi
done
if (( fails > 0 )); then echo "FAIL: $fails check(s)"; exit 1; fi
echo "== all checks passed"
