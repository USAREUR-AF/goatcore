# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C51. Class 1: new rows with site-unique ids.
# Pass beyond the common conditions (inventory §10): a request written and
# approved at A before the cut is released by its requester at both sites
# while cut off. Each site releases it once (a second release at the same
# site is refused), and after heal both uses are at both sites, keyed
# (request, site), each site knowing only its own release as its own. A
# release at two sites is two codes; the resolution-queue entry that would
# report it (docs/design/recovery-code-approval.md §3) is designed, not
# built, and is not checked here.
#
# Driven by: the console's own store (con_store, ../console-store/main.go),
# CreateRecoveryRequest, ApproveRecoveryRequest, then UseRecoveryRequest,
# since the routes that call them are not built.

EXPECT=""
REQUESTER="c51-requester-$RUN@example.org"

seed() {
  con_store a request "c51-subject-$RUN" "c51-$RUN@example.org" "$REQUESTER" > "$SCRATCH/id"
  con_store a approve "$(cat "$SCRATCH/id")" "c51-approver-$RUN@example.org" IAM-ADMIN > "$SCRATCH/approved"
}
use() { con_store "$1" use "$(cat "$SCRATCH/id")" "$2"; }
write_a() {
  use a "c51-someone-else-$RUN@example.org" > "$SCRATCH/a-other"
  use a "$REQUESTER" > "$SCRATCH/a"
  use a "$REQUESTER" > "$SCRATCH/a2"
}
write_b() { use b "$REQUESTER" > "$SCRATCH/b"; }

check() {
  local s id; id="$(cat "$SCRATCH/id")"
  expect_eq "the approval at A, before the cut" "$(cat "$SCRATCH/approved")" approved
  expect_eq "a release at A by someone other than the requester" "$(cat "$SCRATCH/a-other")" \
    "refused: only the person who asked for the code may release it"
  expect_eq "the release at A" "$(cat "$SCRATCH/a")" used
  expect_eq "the release at B" "$(cat "$SCRATCH/b")" used
  expect_eq "a second release at A" "$(cat "$SCRATCH/a2")" "refused: the recovery request was already used at this site: ask again"
  for s in a b; do
    expect_eq "$s: uses of the request" \
      "$(cdb "$s" "SELECT string_agg(site, ',' ORDER BY site) FROM recovery_mint_request_uses WHERE request_id::text = '$id';")" \
      "site_a,site_b"
    expect_eq "$s: the request is used here" "$(con_store "$s" get "$id" | cut -d' ' -f3)" true
  done
}
