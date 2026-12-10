#!/usr/bin/env bats
# SPDX-License-Identifier: Apache-2.0
#
# ansible-preflight.sh refuses any run that reaches a member group of a goatnet
# a passing rehearsal record governs while that group pins a recorded component
# to a digest the record did not test or roll back to (GB-397), whatever the
# play. It fails closed on records it cannot trust. The guard is loaded out of
# the real script so the test cannot drift.

setup() {
  command -v python3 >/dev/null || skip "python3 not installed"
  python3 -c 'import yaml' 2>/dev/null || skip "PyYAML not installed"
  SCRIPT="$BATS_TEST_DIRNAME/../ops/scripts/ansible-preflight.sh"
  GUARD="$BATS_TEST_TMPDIR/guard.sh"
  sed -n '/^goat_rehearsal_gate() {/,/^}/p' "$SCRIPT" > "$GUARD"
  [ -s "$GUARD" ]
  R="$BATS_TEST_TMPDIR/repo"
  A="$R/ops/ansible"
  mkdir -p "$R/ops/release/rehearsals" "$R/ops/pins" "$A/inventory"
  for g in zagros_dev_hosts zagros_dev_b_hosts zagros_hosts; do mkdir -p "$A/group_vars/$g"; done
  cp "$BATS_TEST_DIRNAME/../ops/release/ladder_gate.py" "$BATS_TEST_DIRNAME/../ops/release/rehearsal_gate.py" "$R/ops/release/"
  printf 'rungs: []\nrehearsals: required\n' > "$R/ops/release/ladder.yaml"
  cat > "$R/ops/pins/fleet-pins.yaml" <<'YAML'
goatnets:
  zagros_dev: {members: [zagros_dev_hosts, zagros_dev_b_hosts]}
  zagros: {members: [zagros_hosts]}
components:
  idp: {var: idp_image, fleet: "example/idp@sha256:aaaa", deploy_playbook: idp-deploy.yml}
  router: {var: router_image, fleet: "example/router@sha256:a3a3", deploy_playbook: router-deploy.yml}
  other: {var: other_image, fleet: "example/other@sha256:cccc", deploy_playbook: other-deploy.yml}
YAML
  H=$(printf 'b%.0s' $(seq 64)); E=$(printf 'e%.0s' $(seq 64)); AA=$(printf 'a%.0s' $(seq 64)); H3=$(printf '3%.0s' $(seq 64))
  cat > "$R/ops/release/rehearsals/wave1.yaml" <<YAML
rehearsal: wave1
result: pass
recorded: "2026-12-10"
goatnets: [zagros_dev]
components:
  idp: {digest: "sha256:$H", rollback: ["sha256:$AA"], evidence: lab job}
  router: {digest: "sha256:$H3"}
YAML
  pins zagros_dev_hosts "$H" "$H3"
  pins zagros_hosts "$E" "$E"
  printf '[zagros_dev_hosts]\ndev-01 ansible_host=192.0.2.10\n\n[zagros_hosts]\nprod-01 ansible_host=192.0.2.20\n' > "$A/inventory/hosts.ini"
  printf '[relay_hosts]\nrelay-01 ansible_host=192.0.2.30\n' > "$A/inventory/relay.ini"
}

pins() {
  printf 'idp_image: "example/idp@sha256:%s"\nrouter_image: "example/router@sha256:%s"\nother_image: "example/other@sha256:dddd"\n' \
    "$2" "$3" > "$A/group_vars/$1/pins.yml"
}

run_gate() {
  run env -i PATH="$PATH" REPO_ROOT="$R" "$@" bash -c 'cd "$2" && . "$1" && shift 2 && goat_rehearsal_gate "$@" && echo passed' _ "$GUARD" "$A" "${ARGS[@]}"
}

@test "the gate is called right after the ladder gate, before the staleness bypass" {
  run grep -c '^goat_rehearsal_gate "\$@"$' "$SCRIPT"
  [ "$output" = 1 ]
  ladder_line=$(grep -n '^goat_ladder_gate "\$@"$' "$SCRIPT" | cut -d: -f1)
  gate_line=$(grep -n '^goat_rehearsal_gate "\$@"$' "$SCRIPT" | cut -d: -f1)
  bypass_line=$(grep -n 'GOAT_SKIP_ANSIBLE_PREFLIGHT:-}" = "1"' "$SCRIPT" | head -1 | cut -d: -f1)
  [ "$gate_line" -eq $((ladder_line + 1)) ]
  [ "$gate_line" -lt "$bypass_line" ]
}

@test "pins that match the record pass, for any play" {
  ARGS=(-i inventory/hosts.ini any-play.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *"idp"*"is the digest wave1 rehearsed"* ]]
  [[ "$output" == *passed* ]]
}

@test "a pinned digest that differs from the record is refused, whatever the play" {
  pins zagros_dev_hosts "$E" "$H3"
  ARGS=(-i inventory/hosts.ini other-deploy.yml -l zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"GB-397 rehearsal: idp on zagros_dev_hosts is pinned to sha256:$E"* ]]
  [[ "$output" == *"rehearsed sha256:$H"* ]]
  [[ "$output" == *"Nothing was run"* ]]
  [[ "$output" != *passed* ]]
}

@test "every mismatch is named, not only the first" {
  pins zagros_dev_hosts "$E" "$E"
  ARGS=(-i inventory/hosts.ini site.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"idp on zagros_dev_hosts is pinned to sha256:$E"* ]]
  [[ "$output" == *"router on zagros_dev_hosts is pinned to sha256:$E"* ]]
}

@test "a rollback digest passes, pinned or as an -e override" {
  pins zagros_dev_hosts "$AA" "$H3"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *"rollback digest"* ]]
  pins zagros_dev_hosts "$H" "$H3"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts -e "idp_image=example/idp@sha256:$AA")
  run_gate
  [ "$status" -eq 0 ]
}

@test "an -e override of a recorded image variable is what is judged" {
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts -e "idp_image=x@sha256:$E")
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"is pinned to sha256:$E"* ]]
}

@test "no record for the goatnet passes" {
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *passed* ]]
}

@test "a member group that does not pin the component is not judged" {
  printf 'other_image: "example/other@sha256:dddd"\n' > "$A/group_vars/zagros_dev_b_hosts/pins.yml"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_b_hosts)
  run_gate
  [ "$status" -eq 0 ]
}

@test "the newest passing record wins; failed records are ignored" {
  cat > "$R/ops/release/rehearsals/wave1-rerun.yaml" <<YAML
rehearsal: wave1-rerun
result: pass
recorded: "2026-12-11"
goatnets: [zagros_dev]
components:
  idp: {digest: "sha256:$E"}
YAML
  cat > "$R/ops/release/rehearsals/wave1-bad.yaml" <<YAML
rehearsal: wave1-bad
result: fail
recorded: "2026-12-12"
goatnets: [zagros_dev]
components:
  idp: {digest: "sha256:$H"}
YAML
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"wave1-rerun"*"rehearsed sha256:$E"* ]]
}

@test "a check-only run is not judged" {
  pins zagros_dev_hosts "$E" "$E"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts --syntax-check)
  run_gate
  [ "$status" -eq 0 ]
}

@test "deploy-component's GOAT_LADDER_CHECKED does not skip it" {
  pins zagros_dev_hosts "$E" "$H3"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate GOAT_LADDER_CHECKED=1
  [ "$status" -ne 0 ]
}

@test "a run that names no member group, on an inventory declaring a governed one, refuses" {
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -l dev-01)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"names no member group"*"zagros_dev_hosts"* ]]
}

@test "a run that names no member group, on an inventory with none governed, passes" {
  ARGS=(-i inventory/relay.ini relay.yml -l relay-01)
  run_gate
  [ "$status" -eq 0 ]
}

@test "no rehearsals key and no records directory: no records configured, passes" {
  rm -rf "$R/ops/release/rehearsals"; printf 'rungs: []\n' > "$R/ops/release/ladder.yaml"
  pins zagros_dev_hosts "$E" "$E"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *passed* ]]
}

@test "rehearsals: required with a missing (or misspelled) directory refuses" {
  mv "$R/ops/release/rehearsals" "$R/ops/release/rehearsal"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"rehearsals: required, but ops/release/rehearsals does not exist"* ]]
}

@test "rehearsals: required with an empty directory refuses" {
  rm -f "$R/ops/release/rehearsals/"*
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"holds no record"* ]]
}

@test "a record with a misspelled result refuses" {
  sed -i.bak 's/^result: pass/result: passed/' "$R/ops/release/rehearsals/wave1.yaml"; rm -f "$R/ops/release/rehearsals/"*.bak
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"result 'passed' is not one of"* ]]
}

@test "a record naming an unknown goatnet or component refuses" {
  sed -i.bak 's/goatnets: \[zagros_dev\]/goatnets: [zagros-dev]/' "$R/ops/release/rehearsals/wave1.yaml"; rm -f "$R/ops/release/rehearsals/"*.bak
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"goatnet zagros-dev is not a goatnet"* ]]
  sed -i.bak -e 's/goatnets: \[zagros-dev\]/goatnets: [zagros_dev]/' -e 's/^  router:/  routr:/' "$R/ops/release/rehearsals/wave1.yaml"; rm -f "$R/ops/release/rehearsals/"*.bak
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"component routr is not a component"* ]]
}

@test "a record that is not YAML, or lacks a field, refuses without a traceback" {
  printf 'rehearsal: [broken\n' > "$R/ops/release/rehearsals/broken.yaml"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"broken.yaml: not YAML"* ]]
  [[ "$output" != *Traceback* ]]
  printf 'rehearsal: x\nresult: pass\n' > "$R/ops/release/rehearsals/broken.yaml"
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"broken.yaml: a record needs recorded"* ]]
}
