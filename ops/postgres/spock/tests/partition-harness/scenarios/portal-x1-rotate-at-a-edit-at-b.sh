# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row P6. Rule X1: a credential rotated while another site edits its holder.
# Pass beyond the common conditions (inventory §10, "Old key refused at both
# sites"): while cut off, A rotates an org's API key and B writes the same
# org's row; after heal the old key is accepted at neither site and the new key
# at both.
#
# Driven by: SQL in the shape of the registry's UpdateVendorAPIKey (the write
# behind POST /api/orgs/{vendor}/rotate) at A, portal_rotate_api_key at schema
# version 5 and later: a new vendor_api_keys row, and a goat_revocations row
# for each older key; and RecordBundleDownload at B
# (ops/goat-zenoh-portal/internal/registry/registry.go), a write any site makes
# to the org row (inventory row P34). A rename at B is refused from registry
# schema version 16: the org is A's (portal-c2-vendor-edit-owner-only). A key is accepted
# when its digest names a live key (portal_vendor_ids_for_digest), as
# VendorByAPIKeySHA256 looks it up.

V="h$(xid | cut -c1-9)"
OLD="$(xid)$(xid)"
NEW="$(xid)$(xid)"
# The key is no longer a column of the org row: B's write and A's rotation
# touch different rows, and nothing collides.
EXPECT=""

accepted() { # accepted <site> <digest>  -> orgs that key opens at that site
  reg "$1" "SELECT count(*) FROM portal_vendor_ids_for_digest('$2');"
}

seed() {
  reg_org a "$V"
  reg a "SELECT portal_rotate_api_key('$V', '', '$OLD');" > /dev/null
}
write_a() { reg a "SELECT portal_rotate_api_key('$V', '', '$NEW');" > /dev/null; }
write_b() {
  sleep 1
  reg b "UPDATE vendors SET bundle_downloaded_at = COALESCE(bundle_downloaded_at, $(now_s)),
                            bundle_download_count = bundle_download_count + 1 WHERE prefix = '$V';"
}

check() {
  local s
  for s in a b; do
    expect_eq "$s: orgs the old key opens" "$(accepted "$s" "$OLD")" 0
    expect_eq "$s: orgs the new key opens" "$(accepted "$s" "$NEW")" 1
    expect_eq "$s: the org's download count" "$(reg "$s" "SELECT bundle_download_count FROM vendors WHERE prefix = '$V';")" 1
  done
}
