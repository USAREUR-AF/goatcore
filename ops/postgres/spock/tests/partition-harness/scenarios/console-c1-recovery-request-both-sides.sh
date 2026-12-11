# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C49. Class 1: new rows with site-unique ids.
# Pass beyond the common conditions (inventory §10): while cut off, each
# site writes a request for a recovery code that needs a second person
# (docs/design/recovery-code-approval.md §3), and after heal both requests
# are at both sites, each stamped with the site that wrote it.
#
# Driven by: the console's own store, CreateRecoveryRequest (con_store,
# ../console-store/main.go), since the route that calls it is not built. It
# writes a row of recovery_mint_requests with a random id.

EXPECT=""

request() { # request <site>  -> the new request's id
  con_store "$1" request "c49-subject-$1-$RUN" "c49-$1-$RUN@example.org" "c49-requester-$RUN@example.org"
}
write_a() { request a > "$SCRATCH/a"; }
write_b() { request b > "$SCRATCH/b"; }

check() {
  local w s id
  for w in a b; do
    id="$(cat "$SCRATCH/$w")"
    for s in a b; do
      expect_eq "$s: the request written at $w" \
        "$(cdb "$s" "SELECT count(*) || ' ' || string_agg(site || ' ' || subject, ',') FROM recovery_mint_requests WHERE id::text = '$id';")" \
        "1 site_$w c49-subject-$w-$RUN"
    done
  done
}
