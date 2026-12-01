# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C28. Class 3: a revocation, which any site may make.
# Pass beyond the common conditions (inventory §10): the key is revoked at
# both sites, and neither site's key directory holds it.
#
# Driven by: the console store's own writes, made as the store makes them
# (opk_* in ../admin-stores.sh), and each site's console reconciler.
# Two keys are requested at A before the cut. While cut off, A approves both
# and B revokes both, in this order of commit: B revokes key 2, A approves
# key 2, A approves key 1, B revokes key 1.
#
# Key 1 (the revoke is the later write) converges under whole-row
# last-write-wins alone. Key 2 is R2 (design §3.3): the approval is the later
# write, so A keeps it over B's earlier revoke, and B receives a change from
# revoked to active. operator_keys.status only moves up (requested < active <
# rejected < revoked), so B refuses that change at apply and records it, and
# B's reconciler writes its row again; that write is later than A's approval,
# and A applies it. Both keys end revoked at both sites, and A's reconciler
# removes the files it wrote while the keys were active there.

K1="opk-r1-$RUN"; H1="op-r1-$RUN"
K2="opk-r2-$RUN"; H2="op-r2-$RUN"
# Each site keeps its own later write over the other site's earlier one for
# one of the two keys.
EXPECT="a id_console_onboard resolution operator_keys update_update:keep_local 1
b id_console_onboard resolution operator_keys update_update:keep_local 1"

seed() { opk_request a "$K1" "$H1"; opk_request a "$K2" "$H2"; }
write_a() {
  opk_revoke b "$K2"
  expect_eq "A approves key 2 while cut off" "$(opk_approve a "$K2")" 1
  expect_eq "A approves key 1 while cut off" "$(opk_approve a "$K1")" 1
  opk_wait 20 test -f "$WORK/opkeys-a/$H2.key" || fail "A's reconciler wrote no file for key 2 while it was active at A"
}
write_b() { opk_revoke b "$K1"; }

converged() {
  local s k
  for s in a b; do for k in "$K1" "$K2"; do [[ "$(opk_status "$s" "$k")" == revoked ]] || return 1; done; done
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
    for k in "$K1" "$K2"; do expect_eq "$s: $k" "$(opk_status "$s" "$k")" revoked; done
    for h in "$H1" "$H2"; do expect_eq "$s: key file for $h" "$(opk_file "$s" "$h")" none; done
    expect_eq "$s: secrets held for the two keys" \
      "$(cdb "$s" "SELECT count(*) FROM operator_key_secrets WHERE id IN ('$K1', '$K2');")" 0
  done
  expect_eq "b: key 2's change to active refused at apply and written again" \
    "$(cdb b "SELECT count(*) FROM operator_key_refused WHERE key_id = '$K2' AND status_had = 'revoked'
              AND status_received = 'active' AND reasserted_at IS NOT NULL;")" 1
}
