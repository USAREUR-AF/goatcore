# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C27. Class 2: a decision on an owned record.
# Pass beyond the common conditions (inventory §10): one secret issued, held
# only at the site that approved it; both sites' key directories hold the
# key's verifier and neither holds the key.
#
# Driven by: the console store's own writes, made as the store makes them
# (opk_* in ../admin-stores.sh), and each site's console reconciler.
# A requests a key before the cut. While cut off, A (the owner) approves it,
# and B tries the same guarded approval, which the owner filter refuses.
# The secret goes into operator_key_secrets, which is in no replication set
# (design §3.2); the row carries the verifier, and after heal B's reconciler
# writes it.

K="opk-o-$RUN"; H="op-o-$RUN"
EXPECT=""

seed() { opk_request a "$K" "$H"; }
write_a() { expect_eq "A approves its own key" "$(opk_approve a "$K")" 1; }
write_b() { expect_eq "B's approval of A's key" "$(opk_approve b "$K")" 0; }

granted_both() { [[ "$(opk_file a "$H")" != none && "$(opk_file a "$H")" == "$(opk_file b "$H")" ]]; }

check() {
  opk_wait 20 granted_both || true
  local s v
  v="$(cdb a "SELECT verifier FROM operator_keys WHERE id = '$K';")"
  for s in a b; do
    expect_eq "$s: $K" "$(opk_status "$s" "$K")" active
    expect_eq "$s: key file for $H" "$(opk_file "$s" "$H")" "$H:sha256=$v"
    expect_eq "$s: operator_keys rows holding a secret" "$(cdb "$s" "SELECT count(*) FROM operator_keys WHERE secret <> '';")" 0
  done
  expect_eq "a: secrets held for the key" "$(cdb a "SELECT count(*) FROM operator_key_secrets WHERE id = '$K';")" 1
  expect_eq "b: secrets held for the key" "$(cdb b "SELECT count(*) FROM operator_key_secrets WHERE id = '$K';")" 0
  expect_eq "the verifier is the sha256 of the key A holds" \
    "$(cdb a "SELECT encode(sha256(convert_to(secret, 'UTF8')), 'hex') FROM operator_key_secrets WHERE id = '$K';")" "$v"
}
