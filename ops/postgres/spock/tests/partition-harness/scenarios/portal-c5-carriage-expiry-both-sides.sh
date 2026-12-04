# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row P55. Class 5: a deterministic write that may run at every site.
# Pass beyond the common conditions (inventory §10, "One archived row"): a
# carriage rule's end date has passed. While cut off, the rule list is read at
# both sites, which archives it at each; after heal the rule is archived as
# expired with updated_at equal to its end date at both sites.
#
# Driven by: SQL in the shape of the registry's ArchiveExpiredCarriageRules
# (ops/goat-zenoh-portal/internal/registry/carriage.go), which GET
# /api/carriage/rules and every rule change run first: from schema version
# 14, portal_archive_carriage_rules, which writes archived_at and updated_at =
# the rule's end date, so two sites archiving one rule write the same row. A
# store without it writes its own clock, as the portal did before.
# On heal the two archives meet on one row: the later one, B's, is kept at B
# and applied at A, and the row is the same either way.

RULE="cr_$(xid | cut -c1-16)"
UNTIL="$(( $(now_s) - 60 ))"
EXPECT="b portal_registry resolution carriage_rules update_update:keep_local 1"

seed() {
  reg a "INSERT INTO carriage_rules (id, kind, source_org, pod_org, until, reason, granted_by, accepted_by, state, created_at, updated_at)
         VALUES ('$RULE', 'named', 'src-org', 'pod-org', $UNTIL, 'made at a', 'custodian-a', 'pod-custodian', 'active',
                 $(( UNTIL - 3600 )), $(( UNTIL - 3600 )));" >/dev/null
  sync_all
}
archive() { # archive <site>   ArchiveExpiredCarriageRules
  if [[ "$(reg "$1" "SELECT to_regproc('portal_archive_carriage_rules') IS NOT NULL;")" == t ]]; then
    reg "$1" "SELECT portal_archive_carriage_rules($(now_s));" > /dev/null
    return
  fi
  reg "$1" "UPDATE carriage_rules SET state = 'archived', archived_at = until, archive_reason = 'expired', archived_by = 'expiry',
                   updated_at = $(now_s)
             WHERE state <> 'archived' AND until IS NOT NULL AND until <= $(now_s);"
}
write_a() { archive a; }
write_b() { sleep 1; archive b; }

check() {
  local s
  for s in a b; do
    expect_eq "$s: rule $RULE" \
      "$(reg "$s" "SELECT state || '/' || archive_reason || '/' || archived_at || '/' || updated_at FROM carriage_rules WHERE id = '$RULE';")" \
      "archived/expired/$UNTIL/$UNTIL"
  done
}
