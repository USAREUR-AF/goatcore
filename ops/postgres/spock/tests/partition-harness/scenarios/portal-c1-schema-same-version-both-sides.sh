# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row P22. Class 1, one key taken twice with different content.
# Pass beyond the common conditions (inventory §10, "One row for the version at
# both sites; the replaced upload is in the resolution queue"): while cut off,
# A and B each upload version v2 of one topic's schema, with different bytes.
# topic_schemas.id is derived from (topic_id, version), so both rows take one
# id; on heal Spock keeps the row whose commit time is later and records the
# other in spock.resolutions as insert_exists. Each commit time is its own
# site's clock: B's upload is written last, so B's row wins when the clocks
# agree, and A's wins when B's clock is far enough behind (the chaos run's skew
# fault, 120 s). The scenario reads each upload's commit time at its own site
# before the heal and expects that rule. Both sites then hold the winner's
# bytes, and value_collisions at each site lists the version with the sha256
# kept and the one replaced, so the operator can have the replaced bytes
# uploaded again as a new version.
#
# Driven by: the portal's own InsertSchema
# (ops/goat-zenoh-portal/internal/registry/schemas.go) as uploadSchema calls it,
# run at each site (reg_go schema-upload).

V="h$(xid | cut -c1-9)"
# The resolution rows depend on which upload wins; write_b sets them once both
# commit times are read. Until then, the rows for B's win (the clocks agree).
EXPECT="a portal_registry resolution topic_schemas insert_exists:apply_remote 1
b portal_registry resolution topic_schemas insert_exists:keep_local 1"

upload() { # upload <site> <version> <bytes>  -> the new row's id, or "refused: <reason>"
  reg_go "$1" schema-upload "$V" "$V/harness/schema/v1" "$2" "$3" "site_$1"
}
sha() { printf '%s' "$1" | sha256sum | cut -d' ' -f1; }
seed() {
  reg_org a "$V"
  reg_topic a "$V" "$V/harness/schema/v1" > /dev/null
  upload a v1 "schema v1" > /dev/null
}
committed() { # committed <site>  -> the commit time of <site>'s v2 row, in microseconds of that site's clock
  reg "$1" "SELECT (extract(epoch FROM pg_xact_commit_timestamp(s.xmin)) * 1000000)::bigint
              FROM topic_schemas s JOIN topics t ON t.id = s.topic_id
             WHERE t.vendor_prefix = '$V' AND s.version = 'v2';"
}
write_a() { upload a v2 "schema v2 from a" > "$SCRATCH/a"; committed a > "$SCRATCH/at_a"; }
write_b() {
  local ta tb winner loser
  upload b v2 "schema v2 from b" > "$SCRATCH/b"
  committed b > "$SCRATCH/at_b"
  ta=$(cat "$SCRATCH/at_a"); tb=$(cat "$SCRATCH/at_b")
  [[ "$ta" =~ ^[0-9]+$ && "$tb" =~ ^[0-9]+$ ]] || { fail "commit times not read: a '$ta', b '$tb'"; return 1; }
  [[ "$ta" != "$tb" ]] || { fail "both uploads committed at $ta: the later commit decides, and there is none"; return 1; }
  if (( tb > ta )); then winner=b loser=a; else winner=a loser=b; fi
  echo "$winner" > "$SCRATCH/winner"
  echo "    v2's commit times: a $ta, b $tb (each site's clock); $winner's upload is kept"
  printf '%s portal_registry resolution topic_schemas insert_exists:keep_local 1\n%s portal_registry resolution topic_schemas insert_exists:apply_remote 1\n' \
    "$winner" "$loser" > "$SCRATCH/expect"
}

check() {
  local s tid winner loser kept replaced
  tid=$(reg a "SELECT id FROM topics WHERE vendor_prefix = '$V';")
  winner=$(cat "$SCRATCH/winner"); if [[ "$winner" == a ]]; then loser=b; else loser=a; fi
  kept=$(sha "schema v2 from $winner")
  replaced=$(sha "schema v2 from $loser")
  for s in a b; do
    expect_eq "$s: uploading v2 while cut off" "$(grep -q '^refused' "$SCRATCH/$s" && cat "$SCRATCH/$s" || echo accepted)" accepted
  done
  for s in a b; do
    expect_eq "$s: schema versions of $V's topic, with their bytes" \
      "$(reg "$s" "SELECT coalesce(string_agg(s.version || '=' || coalesce(convert_from(s.content, 'UTF8'), 'no bytes'), ',' ORDER BY s.version), '')
                     FROM topic_schemas s WHERE s.topic_id = $tid;")" \
      "v1=schema v1,v2=schema v2 from $winner"
    expect_eq "$s: resolution queue entries for v2 of $V's topic" \
      "$(reg "$s" "SELECT coalesce(string_agg(kind || ' ' || detail, ' | '), '') FROM value_collisions
                     WHERE table_name = 'topic_schemas' AND value = '$tid,v2';")" \
      "collision version v2 uploaded at two sites with different bytes: sha256 $kept kept, $replaced replaced; upload the replaced bytes as a new version"
  done
}
