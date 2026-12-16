#!/usr/bin/env bats

# rc.sh's set_deviation, on its own: the edit that puts a release candidate on a
# rung as a declared deviation in ops/pins/fleet-pins.yaml. Its reason carries
# the day it was declared, so a re-run on a later day (a run that crosses
# midnight) must leave a deviation that already declares the same value as it
# stands, or the dev step lands a pin PR for nothing.

REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/.." && pwd)"
OLD="ghcr.io/example-org/portal:v1.0.0@sha256:1111111111111111111111111111111111111111111111111111111111111111"
NEW="ghcr.io/example-org/portal:v1.1.0-rc.1@sha256:2222222222222222222222222222222222222222222222222222222222222222"

setup() {
  TMP="$(mktemp -d)"
  WT="$TMP/wt"
  # shellcheck disable=SC2034 # COMP and REF are read by the sourced set_deviation
  COMP=portal
  mkdir -p "$WT/ops/pins"
  cat > "$WT/ops/pins/fleet-pins.yaml" <<EOF
components:
  portal:
    var: portal_image
    # the fleet value
    fleet: "$OLD"
  other:
    var: other_image
    fleet: "$OLD"
EOF
  # The function as rc.sh defines it, with rc.sh's \`run\` reduced to running.
  sed -n '/^set_deviation() {/,/^}/p' "$REPO_ROOT/ops/scripts/rc.sh" > "$TMP/fn.sh"
  [ -s "$TMP/fn.sh" ]
  sed -n '/^fold_fleet() {/,/^}/p' "$REPO_ROOT/ops/scripts/rc.sh" > "$TMP/fold.sh"
  [ -s "$TMP/fold.sh" ]
}

teardown() {
  rm -rf "$TMP"
}

dev() { # $1 value, $2 reason
  run() { "$@"; }
  # shellcheck disable=SC2034
  REF="$1"
  # shellcheck disable=SC1091
  . "$TMP/fn.sh"
  set_deviation e2e_dev "$2"
}

fold() { # $1 value; folds e2e_dev
  run() { "$@"; }
  # shellcheck disable=SC2034 # read by the sourced fold_fleet
  REF="$1" FLEET="$OLD" TAG=portal/v1.1.0-rc.1 REC="$TMP/rec.yaml"
  # shellcheck disable=SC1091
  . "$TMP/fold.sh"
  fold_fleet e2e_dev
}

@test "a first declaration adds the deviation with its reason" {
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-13, ADR 1173), nominated by A Person: the dev-rung candidate."
  grep -q "      e2e_dev:" "$WT/ops/pins/fleet-pins.yaml"
  grep -q "        value: \"$NEW\"" "$WT/ops/pins/fleet-pins.yaml"
  grep -q "(2026-11-13, ADR 1173)" "$WT/ops/pins/fleet-pins.yaml"
}

@test "re-declaring the same value on a later day leaves the table byte-identical" {
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-13, ADR 1173), nominated by A Person: the dev-rung candidate."
  cp "$WT/ops/pins/fleet-pins.yaml" "$TMP/before.yaml"
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-14, ADR 1173), nominated by A Person: the dev-rung candidate."
  cmp "$TMP/before.yaml" "$WT/ops/pins/fleet-pins.yaml"
}

@test "a different value replaces the deviation and its reason where it stands" {
  dev "$OLD" "an earlier candidate (2026-11-01)"
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-14, ADR 1173), nominated by A Person: the dev-rung candidate."
  grep -q "        value: \"$NEW\"" "$WT/ops/pins/fleet-pins.yaml"
  grep -q "(2026-11-14, ADR 1173)" "$WT/ops/pins/fleet-pins.yaml"
  if grep -q "an earlier candidate" "$WT/ops/pins/fleet-pins.yaml"; then false; fi
  [ "$(grep -c '      e2e_dev:' "$WT/ops/pins/fleet-pins.yaml")" = 1 ]
}

@test "a row that declares storage_tls gets it copied beside the new value, with the check-the-label reason" {
  sed -i 's|^    var: portal_image$|    var: portal_image\n    storage_tls: none|' "$WT/ops/pins/fleet-pins.yaml"
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-13, ADR 1173), nominated by A Person: the dev-rung candidate."
  grep -q "        storage_tls: none" "$WT/ops/pins/fleet-pins.yaml"
  grep -q "storage_tls copied from the fleet row: check the image label." "$WT/ops/pins/fleet-pins.yaml"
  python3 -c 'import sys, yaml; d = yaml.safe_load(open(sys.argv[1])); assert d["components"]["portal"]["deviations"]["e2e_dev"]["storage_tls"] == "none"' "$WT/ops/pins/fleet-pins.yaml"
}

@test "a row that declares no storage_tls gets none written" {
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-13, ADR 1173), nominated by A Person: the dev-rung candidate."
  if grep -q "storage_tls" "$WT/ops/pins/fleet-pins.yaml"; then false; fi
}

@test "with the candidate's commit, the deviation names it beside the value" {
  SRC_COMMIT=0123456789abcdef0123456789abcdef01234567
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-13, ADR 1173), nominated by A Person: the dev-rung candidate."
  python3 -c 'import sys, yaml; d = yaml.safe_load(open(sys.argv[1])); assert d["components"]["portal"]["deviations"]["e2e_dev"]["source_commit"] == sys.argv[2]' "$WT/ops/pins/fleet-pins.yaml" "$SRC_COMMIT"
  grep -A1 "        value: \"$NEW\"" "$WT/ops/pins/fleet-pins.yaml" | grep -q "        source_commit: $SRC_COMMIT"
}

@test "without a commit, the deviation names none" {
  SRC_COMMIT=""
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-13, ADR 1173), nominated by A Person: the dev-rung candidate."
  if grep -q "source_commit" "$WT/ops/pins/fleet-pins.yaml"; then false; fi
}

@test "the fold puts the candidate's commit on the row, replacing the one it had" {
  sed -i '0,/^    fleet: /s|^\(    fleet: .*\)$|\1\n    source_commit: 1111111111111111111111111111111111abcdef|' "$WT/ops/pins/fleet-pins.yaml"
  SRC_COMMIT=2222222222222222222222222222222222abcdef
  dev "$NEW" "RC portal/v1.1.0-rc.1 (2026-11-13, ADR 1173), nominated by A Person: the dev-rung candidate."
  fold "$NEW"
  python3 -c 'import sys, yaml; d = yaml.safe_load(open(sys.argv[1]))["components"]; p = d["portal"]; assert p["fleet"] == sys.argv[2] and p["source_commit"] == "2"*34 + "abcdef" and "deviations" not in p, p; assert "source_commit" not in d["other"], d["other"]' "$WT/ops/pins/fleet-pins.yaml" "$NEW"
  [ "$(grep -c 'source_commit:' "$WT/ops/pins/fleet-pins.yaml")" = 1 ]
}
