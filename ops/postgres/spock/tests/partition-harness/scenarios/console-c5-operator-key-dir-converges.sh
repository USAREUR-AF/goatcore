# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C29. Class 5: the key directory each site's portal reads.
# Pass beyond the common conditions (inventory §10): the key directory is
# equal at both sites.
#
# Driven by: the console store's own writes, made as the store makes them
# (opk_* in ../admin-stores.sh), and each site's console reconciler.
# A requests a key before the cut and approves it while cut off, so B's copy
# of the row is stale (still requested) for the whole cut. B's reconciler
# acts on no requested row, so it neither writes nor removes anything for the
# key; A's file, written by A's reconciler, survives every sweep at A. After
# heal B's reconciler writes the same verifier line.

K="opk-d-$RUN"; H="op-d-$RUN"
EXPECT=""

seed() { opk_request a "$K" "$H"; }
write_a() {
  expect_eq "A approves the key while cut off" "$(opk_approve a "$K")" 1
  opk_wait 20 test -f "$WORK/opkeys-a/$H.key" || fail "A's reconciler wrote no file for the key"
  stat -c %i "$WORK/opkeys-a/$H.key" > "$SCRATCH/inode" 2>/dev/null || true
}
write_b() {
  sleep 3  # three passes of B's reconciler over its stale row
  expect_eq "b, cut off: the row" "$(opk_status b "$K")" requested
  expect_eq "b, cut off: key file for $H" "$(opk_file b "$H")" none
}

granted_both() { [[ "$(opk_file b "$H")" != none ]]; }

check() {
  opk_wait 20 granted_both || true
  expect_eq "key file for $H, a vs b" "$(opk_file a "$H")" "$(opk_file b "$H")"
  expect_eq "a: key file for $H still the one written while cut off" \
    "$(stat -c %i "$WORK/opkeys-a/$H.key" 2>/dev/null || echo none)" "$(cat "$SCRATCH/inode")"
}
