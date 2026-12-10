# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C50. Class 1: new rows with site-unique ids.
# Pass beyond the common conditions (inventory §10): a request written at A
# before the cut is approved at both sites while cut off, by a different
# identity administrator at each. After heal both approvals are at both
# sites, keyed (request, site), and both sites name the same approver: the
# earliest approval's, ties to the lower site name. A second approval at the
# same site is refused.
#
# Driven by: the console's own store (con_store, ../console-store/main.go),
# CreateRecoveryRequest, then ApproveRecoveryRequest with its
# RecoveryApprovalCheck, since the routes that call them are not built.

EXPECT=""

seed() {
  con_store a request "c50-subject-$RUN" "c50-$RUN@example.org" "c50-requester-$RUN@example.org" > "$SCRATCH/id"
}
approve() { # approve <site> <approver>  -> approved | refused: <reason>
  con_store "$1" approve "$(cat "$SCRATCH/id")" "$2" IAM-ADMIN
}
write_a() {
  approve a "c50-approver-a-$RUN@example.org" > "$SCRATCH/a"
  approve a "c50-approver-a2-$RUN@example.org" > "$SCRATCH/a2"
}
write_b() { approve b "c50-approver-b-$RUN@example.org" > "$SCRATCH/b"; }

check() {
  local s id; id="$(cat "$SCRATCH/id")"
  expect_eq "the approval at A" "$(cat "$SCRATCH/a")" approved
  expect_eq "the approval at B" "$(cat "$SCRATCH/b")" approved
  expect_eq "a second approval at A" "$(cat "$SCRATCH/a2")" "refused: the recovery request is already approved at this site"
  for s in a b; do
    expect_eq "$s: approvals of the request" \
      "$(cdb "$s" "SELECT string_agg(site || ' ' || approver, ',' ORDER BY site) FROM recovery_mint_approvals WHERE request_id::text = '$id';")" \
      "site_a c50-approver-a-$RUN@example.org,site_b c50-approver-b-$RUN@example.org"
    expect_eq "$s: the request's approver" "$(con_store "$s" get "$id" | cut -d' ' -f2)" \
      "$(cdb a "SELECT approver FROM recovery_mint_approvals WHERE request_id::text = '$id' ORDER BY approved_at, site LIMIT 1;")"
  done
}
