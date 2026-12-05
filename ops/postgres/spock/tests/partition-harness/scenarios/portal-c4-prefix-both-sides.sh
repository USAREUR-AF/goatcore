# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row P2. Class 4: unique by value.
# Pass beyond the common conditions (inventory §10, "One queue entry"): while
# cut off, each site registers an org under one prefix on a goatnet without a
# slot pool, with different facts, and after heal the prefix is one entry in the
# resolution queue at each site. The hub then resolves it for A (design
# island-mode-multi-writer.md §5.1, "Resolution queue"): vendor_delete of B's
# org row is carried out by B, its owner, then vendor_resave of A's by A, which
# re-issues A's row so it reaches B, which refused it at heal. One org row for
# the prefix, A's, is then at both sites, and a topic A registered under the
# prefix while cut off is still at both: B's delete cascades to nothing.
#
# Driven by: SQL in the shape of the registry's CreateVendor
# (ops/goat-zenoh-portal/internal/registry/registry.go), the write behind
# POST /api/orgs, as reg_org in ../admin-stores.sh writes it (the org row holds
# no API key from schema version 5), and the hub's directives as the
# spock-hub-directives role carries them out. The vendors key is a random id and
# the prefix a secondary unique index, so on heal each site refuses the other's
# row (23505 on vendors_prefix_key, logged in spock.exception_log).

V="h$(xid | cut -c1-9)"
# The collision at each site, and the resolution's delete of a row that site
# never held: B's delete of its org at A, A's resave (a delete, then an insert)
# at B.
EXPECT="a portal_registry exception vendors INSERT:unique 1
a portal_registry resolution vendors delete_delete:skip 1
b portal_registry exception vendors INSERT:unique 1
b portal_registry resolution vendors delete_delete:skip 1"

register() { # register <site>   CreateVendor then ApproveVendor, as reg_org, with the site's own display name
  reg "$1" "INSERT INTO vendors (prefix, display_name, approved_at, approver, created_at)
            VALUES ('$V', 'registered at $1', $(now_s), 'partition-harness', $(now_s));"
  reg "$1" "SELECT id FROM vendors WHERE prefix = '$V';" > "$SCRATCH/id-$1"
}
write_a() { register a; reg_topic a "$V" "$V/c4/**" > "$SCRATCH/topic-a"; }
write_b() { sleep 1; register b; }

after_heal() {
  local s
  for s in a b; do
    expect_eq "$s: queue entries for $V before the resolution" "$(queue_entries "$s" portal_registry vendors "$V")" 1
  done
  directive a vendor_delete "$(cat "$SCRATCH/id-b")" > "$SCRATCH/dir-delete"
  directive a vendor_resave "$(cat "$SCRATCH/id-a")" > "$SCRATCH/dir-resave"
  sync_all
  apply_directives b
  sync_all
  apply_directives a
  sync_all
}

check() {
  local s
  for s in a b; do
    expect_eq "$s: org rows for $V" \
      "$(reg "$s" "SELECT string_agg(id || ' ' || display_name, ',') FROM vendors WHERE prefix = '$V';")" \
      "$(cat "$SCRATCH/id-a") registered at a"
    expect_eq "$s: topics under $V" \
      "$(reg "$s" "SELECT string_agg(id::text, ',') FROM topics WHERE vendor_prefix = '$V';")" "$(cat "$SCRATCH/topic-a")"
    expect_eq "$s: queue entries for $V" "$(queue_entries "$s" portal_registry vendors "$V")" 1
  done
  expect_eq "b: vendor_delete" "$(verdict b "$(cat "$SCRATCH/dir-delete")" | cut -d' ' -f1)" applied
  expect_eq "a: vendor_resave" "$(verdict a "$(cat "$SCRATCH/dir-resave")" | cut -d' ' -f1)" applied
}
