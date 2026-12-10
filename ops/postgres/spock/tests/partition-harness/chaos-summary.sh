#!/usr/bin/env bash
# The nightly chaos run's job summary (ADR 1322; .github/workflows/chaos-nightly.yml):
# one Markdown table of a harness run's scenarios under one fault class, from
# run.sh's results (RESULTS: scenario, PASS/FAIL/NOT RUN, first failure) and
# convergence times (HARNESS_CONVERGE: scenario, seconds from the heal).
#
# Usage: bash chaos-summary.sh <dir holding results.tsv and converge.tsv> <fault> <shard>
set -euo pipefail
dir="$1" fault="$2" shard="$3"
res="$dir/results.tsv" conv="$dir/converge.tsv"
echo "### Partition harness, fault \`$fault\`, shard $shard of 3"
echo
if [[ ! -s "$res" ]]; then
  echo "No scenario results: the run stopped before the first scenario (see the harness step's log)."
  exit 0
fi
awk -F'\t' '$2 == "PASS" { p++ } $2 == "FAIL" { f++ } $2 == "NOT RUN" { n++ }
  END { printf "%d passed, %d failed, %d not run.\n\n", p, f, n }' "$res"
echo "| Scenario | Result | Converged (s) | First failure |"
echo "|---|---|---|---|"
awk -F'\t' 'NR == FNR { c[$1] = $2; next }
  { why = $3; gsub(/\|/, "\\|", why); printf "| %s | %s | %s | %s |\n", $1, $2, ($1 in c ? c[$1] : ""), why }' \
  <([[ -f "$conv" ]] && cat "$conv" || true) "$res"
if [[ -s "$conv" ]]; then
  echo
  awk -F'\t' '$2 != "" { n++; s += $2; if ($2 > m) m = $2 } END { if (n) printf "Convergence over %d scenarios: mean %.1f s, max %d s.\n", n, s / n, m }' "$conv"
fi
