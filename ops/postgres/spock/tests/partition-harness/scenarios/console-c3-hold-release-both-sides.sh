# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C17. Class 3: a release of a dormancy hold.
# Pass beyond the common conditions (inventory §10, "One release per hold"):
# while cut off, an operator releases the same hold at A and at B; both
# consoles accept it, and after heal each site holds one release action for
# that hold, so no site's runner carries the release out a second time.
#
# Driven by: the real console at each site (../admin-stores.sh), the operator
# page POST /holds/{peer}/release through the trusted proxy, which checks the
# hold record and the live peer (the NetBird API stand-in) and queues the
# release through EnqueueHoldAction
# (ops/goat-id-console/internal/onboardstore/actions.go). Before the cut the
# lifecycle sweep's record holds the peer, and NetBird lists it in the hold
# group only.

PEER="peer-$(xid | cut -c1-12)"
HOLD="$(( $(now_s) - 86400 ))"
# Both sites write the release under the one id derived from the hold
# (HoldActionID); the second insert of it is an insert_exists resolution at
# each site, B's later write kept at both.
EXPECT="a id_console_onboard resolution onboard_actions insert_exists:apply_remote 1
b id_console_onboard resolution onboard_actions insert_exists:keep_local 1"

seed() { hold_record "$PEER" "$HOLD"; live_peer "$PEER" All "$NB_HOLD_GROUP"; }
release() { # release <site>  -> the HTTP status of the release page's confirm
  op "$1" POST "/holds/$PEER/release" -o /dev/null -w '%{http_code}' \
    --data-urlencode "csrf=$(op_csrf "$1")" --data-urlencode "entered_at=$HOLD"
}
releases() { # releases <site> [status ...]  -> release actions for the hold at that site, in those statuses (all when none)
  local site="$1" in=""; shift
  [[ $# -eq 0 ]] || in="AND status IN ($(printf "'%s'," "$@" | sed 's/,$//'))"
  cdb "$site" "SELECT count(*) FROM onboard_actions WHERE kind = 'release_hold'
                 AND params::jsonb->>'peer_id' = '$PEER'
                 AND params::jsonb->>'hold_entered_at' = '$(jq -rn --argjson at "$HOLD" '$at | todate')' $in;"
}
write_a() { release a > "$SCRATCH/a"; releases a > "$SCRATCH/a.rows"; }
write_b() { release b > "$SCRATCH/b"; releases b > "$SCRATCH/b.rows"; }

check() {
  local s
  expect_eq "a: release while cut off" "$(cat "$SCRATCH/a")" 303
  expect_eq "b: release while cut off" "$(cat "$SCRATCH/b")" 303
  expect_eq "a: release actions while cut off" "$(cat "$SCRATCH/a.rows")" 1
  expect_eq "b: release actions while cut off" "$(cat "$SCRATCH/b.rows")" 1
  for s in a b; do
    expect_eq "$s: release actions for $PEER's hold after heal" "$(releases "$s")" 1
    expect_eq "$s: pending release actions for $PEER's hold after heal" "$(releases "$s" queued claimed)" 1
  done
}
