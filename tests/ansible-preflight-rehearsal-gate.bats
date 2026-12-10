#!/usr/bin/env bats
# SPDX-License-Identifier: Apache-2.0
#
# ansible-preflight.sh refuses a play that would deploy a component to a goatnet
# a passing rehearsal record governs at a digest that record did not test
# (GB-397), naming each mismatch. The guard is loaded out of the real script so
# the test cannot drift.

setup() {
  command -v python3 >/dev/null || skip "python3 not installed"
  python3 -c 'import yaml' 2>/dev/null || skip "PyYAML not installed"
  SCRIPT="$BATS_TEST_DIRNAME/../ops/scripts/ansible-preflight.sh"
  GUARD="$BATS_TEST_TMPDIR/guard.sh"
  sed -n '/^goat_rehearsal_gate() {/,/^}/p' "$SCRIPT" > "$GUARD"
  [ -s "$GUARD" ]
  R="$BATS_TEST_TMPDIR/repo"
  mkdir -p "$R/ops/release/rehearsals" "$R/ops/pins"
  for g in zagros_dev_hosts zagros_hosts; do mkdir -p "$R/ops/ansible/group_vars/$g"; done
  cp "$BATS_TEST_DIRNAME/../ops/release/ladder_gate.py" "$BATS_TEST_DIRNAME/../ops/release/rehearsal_gate.py" "$R/ops/release/"
  cat > "$R/ops/pins/fleet-pins.yaml" <<'YAML'
goatnets:
  zagros_dev: {members: [zagros_dev_hosts]}
  zagros: {members: [zagros_hosts]}
components:
  idp: {var: idp_image, fleet: "example/idp@sha256:aaaa", deploy_playbook: idp-deploy.yml}
  idp-admin: {var: idp_admin_image, fleet: "example/idp-admin@sha256:a1a1", deploy_playbook: idp-deploy.yml}
  other: {var: other_image, fleet: "example/other@sha256:cccc", deploy_playbook: idp-deploy.yml}
  idp-agent: {var: idp_agent_image, fleet: "example/idp-agent@sha256:a2a2", deploy_playbook: idp-agent-deploy.yml, coupled_with: [idp]}
YAML
  cat > "$R/ops/release/rehearsals/wave1.yaml" <<'YAML'
rehearsal: wave1
result: pass
recorded: "2026-12-10"
goatnets: [zagros_dev]
components:
  idp:
    digest: sha256:bbbb
    rollback: [sha256:aaaa]
    evidence: lab job, steps 1 to 6
  idp-admin:
    digest: sha256:b1b1
    rollback: [sha256:a1a1]
  idp-agent:
    digest: sha256:b2b2
    rollback: [sha256:a2a2]
YAML
  printf 'idp_image: "example/idp@sha256:bbbb"\nidp_admin_image: "example/idp-admin@sha256:b1b1"\nother_image: "example/other@sha256:dddd"\nidp_agent_image: "example/idp-agent@sha256:b2b2"\n' \
    > "$R/ops/ansible/group_vars/zagros_dev_hosts/pins.yml"
  printf 'idp_image: "example/idp@sha256:9999"\n' > "$R/ops/ansible/group_vars/zagros_hosts/pins.yml"
}

run_gate() {
  run env -i PATH="$PATH" REPO_ROOT="$R" "$@" bash -c '. "$1"; shift; goat_rehearsal_gate "$@"; echo passed' _ "$GUARD" "${ARGS[@]}"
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

@test "rendered pins that match the rehearsal pass" {
  ARGS=(-i inv.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *"is the digest wave1 rehearsed"* ]]
  [[ "$output" == *passed* ]]
}

@test "a rendered pin that differs is refused, naming the component and both digests" {
  printf 'idp_image: "example/idp@sha256:eeee"\nidp_admin_image: "example/idp-admin@sha256:b1b1"\n' \
    > "$R/ops/ansible/group_vars/zagros_dev_hosts/pins.yml"
  ARGS=(-i inv.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"GB-397 rehearsal: idp on zagros_dev_hosts would deploy sha256:eeee"* ]]
  [[ "$output" == *"rehearsed sha256:bbbb"* ]]
  [[ "$output" == *"Nothing was run"* ]]
  [[ "$output" != *passed* ]]
}

@test "every mismatch is named, not only the first" {
  printf 'idp_image: "example/idp@sha256:eeee"\nidp_admin_image: "example/idp-admin@sha256:e1e1"\n' \
    > "$R/ops/ansible/group_vars/zagros_dev_hosts/pins.yml"
  ARGS=(-i inv.ini idp-deploy.yml -l zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"idp on zagros_dev_hosts would deploy sha256:eeee"* ]]
  [[ "$output" == *"idp-admin on zagros_dev_hosts would deploy sha256:e1e1"* ]]
}

@test "an -e override of the image variable is what is judged" {
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts -e idp_image=example/idp@sha256:ffff)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"would deploy sha256:ffff"* ]]
}

@test "a rollback to a digest the rehearsal rolled back to passes" {
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts -e idp_image=example/idp@sha256:aaaa)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *"rolled back to"* ]]
}

@test "a component no record names is not judged" {
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" != *"other "* ]]
}

@test "a goatnet no record governs is not judged" {
  ARGS=(idp-deploy.yml -e target=zagros_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *passed* ]]
}

@test "the newest passing record wins; failed records are ignored" {
  cat > "$R/ops/release/rehearsals/wave1-rerun.yaml" <<'YAML'
rehearsal: wave1-rerun
result: pass
recorded: "2026-12-11"
goatnets: [zagros_dev]
components:
  idp: {digest: "sha256:eeee", rollback: ["sha256:aaaa"]}
YAML
  cat > "$R/ops/release/rehearsals/wave1-bad.yaml" <<'YAML'
rehearsal: wave1-bad
result: fail
recorded: "2026-12-12"
goatnets: [zagros_dev]
components:
  idp: {digest: "sha256:bbbb"}
YAML
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"wave1-rerun"*"rehearsed sha256:eeee"* ]]
}

@test "a record that cannot be read refuses" {
  printf 'rehearsal: broken\nresult: pass\n' > "$R/ops/release/rehearsals/broken.yaml"
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"GB-397 rehearsal: ops/release/rehearsals/broken.yaml: a passing record needs"* ]]
}

@test "a tree with no records passes" {
  rm -rf "$R/ops/release/rehearsals"
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts -e idp_image=example/idp@sha256:ffff)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *passed* ]]
}

@test "a check-only run is not judged" {
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts -e idp_image=example/idp@sha256:ffff --syntax-check)
  run_gate
  [ "$status" -eq 0 ]
}

@test "deploy-component's GOAT_LADDER_CHECKED does not skip it" {
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts -e idp_image=example/idp@sha256:ffff)
  run_gate GOAT_LADDER_CHECKED=1
  [ "$status" -ne 0 ]
}

@test "a component coupled with the deployed one is judged by its play" {
  printf 'idp_image: "example/idp@sha256:bbbb"\nidp_admin_image: "example/idp-admin@sha256:b1b1"\nidp_agent_image: "example/idp-agent@sha256:e2e2"\n' \
    > "$R/ops/ansible/group_vars/zagros_dev_hosts/pins.yml"
  ARGS=(idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"idp-agent on zagros_dev_hosts would deploy sha256:e2e2"* ]]
}
