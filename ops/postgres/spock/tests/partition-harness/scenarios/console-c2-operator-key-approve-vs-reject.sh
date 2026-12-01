# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C27. Class 2, with operator_keys.status an absorbing rank (design §3.3, R2).
# Pass beyond the common conditions (inventory §10): the key is rejected at
# both sites, and neither site's key directory holds it.
#
# Driven by: the console store's own writes, made as the store makes them
# (opk_* in ../admin-stores.sh), and each site's console reconciler.
# Two keys are requested at A before the cut. While cut off, A approves both
# and B rejects both, in this order of commit: B rejects key 1, A approves
# key 1, A approves key 2, B rejects key 2. A reject is an owner decision;
# B's here stands for any reject that reaches a key's row while another site
# approves it. The rank, not the owner filter, is what is under test.
#
# rejected ranks above active, so each key ends rejected at both sites: for
# key 1 B refuses A's later approval at apply and writes its row again; for
# key 2 B's reject is the later write. A's reconciler removes the files it
# wrote while the keys were active at A, and deletes the secrets A minted.

K1="opk-j1-$RUN"; H1="op-j1-$RUN"
K2="opk-j2-$RUN"; H2="op-j2-$RUN"
# Each site keeps its own later write over the other site's earlier one for
# one of the two keys.
EXPECT="a id_console_onboard resolution operator_keys update_update:keep_local 1
b id_console_onboard resolution operator_keys update_update:keep_local 1"

seed() { opk_request a "$K1" "$H1"; opk_request a "$K2" "$H2"; }
write_a() {
  opk_reject b "$K1"
  expect_eq "A approves key 1 while cut off" "$(opk_approve a "$K1")" 1
  expect_eq "A approves key 2 while cut off" "$(opk_approve a "$K2")" 1
  opk_wait 20 test -f "$WORK/opkeys-a/$H1.key" || fail "A's reconciler wrote no file for key 1 while it was active at A"
}
write_b() { opk_reject b "$K2"; }

converged() {
  local s k
  for s in a b; do for k in "$K1" "$K2"; do [[ "$(opk_status "$s" "$k")" == rejected ]] || return 1; done; done
}
files_gone() {
  local s h
  for s in a b; do for h in "$H1" "$H2"; do [[ "$(opk_file "$s" "$h")" == none ]] || return 1; done; done
}

check() {
  opk_wait 30 converged || true
  opk_wait 10 files_gone || true
  local s k h
  for s in a b; do
    for k in "$K1" "$K2"; do expect_eq "$s: $k" "$(opk_status "$s" "$k")" rejected; done
    for h in "$H1" "$H2"; do expect_eq "$s: key file for $h" "$(opk_file "$s" "$h")" none; done
    expect_eq "$s: secrets held for the two keys" \
      "$(cdb "$s" "SELECT count(*) FROM operator_key_secrets WHERE id IN ('$K1', '$K2');")" 0
  done
  expect_eq "b: key 1's change to active refused at apply and written again" \
    "$(cdb b "SELECT count(*) FROM operator_key_refused WHERE key_id = '$K1' AND status_had = 'rejected'
              AND status_received = 'active' AND reasserted_at IS NOT NULL;")" 1
}
