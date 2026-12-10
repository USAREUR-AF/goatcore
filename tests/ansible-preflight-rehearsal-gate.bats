#!/usr/bin/env bats
# SPDX-License-Identifier: Apache-2.0
#
# ansible-preflight.sh refuses a play that would deploy a component to a goatnet
# a passing rehearsal record governs at a digest that record did not test
# (GB-397), naming each mismatch, and fails closed on what it cannot read. The
# guard is loaded out of the real script so the test cannot drift.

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
  for g in zagros_dev_hosts zagros_hosts; do mkdir -p "$A/group_vars/$g"; done
  cp "$BATS_TEST_DIRNAME/../ops/release/rehearsal_gate.py" "$R/ops/release/"
  printf 'rungs: []\nrehearsals: required\n' > "$R/ops/release/ladder.yaml"
  cat > "$R/ops/pins/fleet-pins.yaml" <<'YAML'
goatnets:
  zagros_dev: {members: [zagros_dev_hosts]}
  zagros: {members: [zagros_hosts]}
components:
  idp: {var: idp_image, fleet: "example/idp@sha256:aaaa", deploy_playbook: idp-deploy.yml}
  idp-admin: {var: idp_admin_image, fleet: "example/idp-admin@sha256:a1a1", deploy_playbook: idp-deploy.yml}
  other: {var: other_image, fleet: "example/other@sha256:cccc", deploy_playbook: idp-deploy.yml}
  idp-agent: {var: idp_agent_image, fleet: "example/idp-agent@sha256:a2a2", deploy_playbook: idp-agent-deploy.yml, coupled_with: [idp]}
  router: {var: router_image, fleet: "example/router@sha256:a3a3", deploy_playbook: router-deploy.yml}
YAML
  H=$(printf 'b%.0s' $(seq 64)); E=$(printf 'e%.0s' $(seq 64)); AA=$(printf 'a%.0s' $(seq 64))
  H1=$(printf '1%.0s' $(seq 64)); H2=$(printf '2%.0s' $(seq 64)); H3=$(printf '3%.0s' $(seq 64))
  cat > "$R/ops/release/rehearsals/wave1.yaml" <<YAML
rehearsal: wave1
result: pass
recorded: "2026-12-10"
goatnets: [zagros_dev]
components:
  idp: {digest: "sha256:$H", rollback: ["sha256:$AA"], evidence: lab job}
  idp-admin: {digest: "sha256:$H1"}
  idp-agent: {digest: "sha256:$H2"}
  router: {digest: "sha256:$H3"}
YAML
  pins "$H" "$H1" "$H2" "$H3"
  printf 'idp_image: "example/idp@sha256:%s"\n' "$E" > "$A/group_vars/zagros_hosts/pins.yml"
  cat > "$A/inventory/hosts.ini" <<'INI'
[zagros_dev_hosts]
dev-01 ansible_host=192.0.2.10

[zagros_hosts]
prod-01 ansible_host=192.0.2.20

[mgmt_hosts:children]
zagros_dev_hosts
zagros_hosts
INI
  printf -- '- name: idp\n  hosts: "{{ target | mandatory }}"\n  tasks: []\n' > "$A/idp-deploy.yml"
  printf -- '- name: router\n  hosts: mgmt_hosts\n  tasks: []\n' > "$A/router-deploy.yml"
  printf -- '- ansible.builtin.import_playbook: router-deploy.yml\n- name: other\n  hosts: "{{ target }}"\n  tasks: []\n' > "$A/site-services.yml"
}

pins() {
  printf 'idp_image: "example/idp@sha256:%s"\nidp_admin_image: "example/idp-admin@sha256:%s"\nother_image: "example/other@sha256:dddd"\nidp_agent_image: "example/idp-agent@sha256:%s"\nrouter_image: "example/router@sha256:%s"\n' \
    "$1" "$2" "$3" "$4" > "$A/group_vars/zagros_dev_hosts/pins.yml"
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

@test "rendered pins that match the rehearsal pass" {
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *"is the digest wave1 rehearsed"* ]]
  [[ "$output" == *passed* ]]
}

@test "a rendered pin that differs is refused, naming the component and both digests" {
  pins "$E" "$H1" "$H2" "$H3"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"GB-397 rehearsal: idp on zagros_dev_hosts would deploy sha256:$E"* ]]
  [[ "$output" == *"rehearsed sha256:$H"* ]]
  [[ "$output" == *"Nothing was run"* ]]
  [[ "$output" != *passed* ]]
}

@test "every mismatch is named, not only the first" {
  pins "$E" "$E" "$H2" "$H3"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=x -l zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"idp on zagros_dev_hosts would deploy sha256:$E"* ]]
  [[ "$output" == *"idp-admin on zagros_dev_hosts would deploy sha256:$E"* ]]
}

@test "a rollback digest passes" {
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts -e "idp_image=example/idp@sha256:$AA")
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" == *"rollback digest"* ]]
}

@test "a coupled component is judged by its partner's play" {
  pins "$H" "$H1" "$E" "$H3"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"idp-agent on zagros_dev_hosts would deploy sha256:$E"* ]]
}

@test "a component no record names, and a goatnet no record governs, are not judged" {
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_hosts)
  run_gate
  [ "$status" -eq 0 ]
  [[ "$output" != *"other "* ]]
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
  pins "$E" "$E" "$E" "$E"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts --syntax-check)
  run_gate
  [ "$status" -eq 0 ]
}

@test "deploy-component's GOAT_LADDER_CHECKED does not skip it" {
  pins "$E" "$H1" "$H2" "$H3"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate GOAT_LADDER_CHECKED=1
  [ "$status" -ne 0 ]
}

# B1: imported plays
@test "a play that imports a deploy play is judged on the imported component" {
  pins "$H" "$H1" "$H2" "$E"
  ARGS=(-i inventory/hosts.ini site-services.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"router on zagros_dev_hosts would deploy sha256:$E"* ]]
}

# B2: records the gate cannot trust
@test "no rehearsals key and no records directory: no records configured, passes" {
  rm -rf "$R/ops/release/rehearsals"; printf 'rungs: []\n' > "$R/ops/release/ladder.yaml"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts -e "idp_image=x@sha256:$E")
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

@test "a record naming an unknown goatnet refuses" {
  sed -i.bak 's/goatnets: \[zagros_dev\]/goatnets: [zagros-dev]/' "$R/ops/release/rehearsals/wave1.yaml"; rm -f "$R/ops/release/rehearsals/"*.bak
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"goatnet zagros-dev is not a goatnet"* ]]
}

@test "a record naming an unknown component refuses" {
  sed -i.bak 's/^  idp-admin:/  idp-adm:/' "$R/ops/release/rehearsals/wave1.yaml"; rm -f "$R/ops/release/rehearsals/"*.bak
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e target=zagros_dev_hosts)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"component idp-adm is not a component"* ]]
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

# B3: host patterns the gate must resolve
@test "-l <host> resolves through the inventory and is judged" {
  pins "$H" "$H1" "$H2" "$E"
  ARGS=(-i inventory/hosts.ini router-deploy.yml -l dev-01)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"router on zagros_dev_hosts would deploy"* ]]
}

@test "a literal hosts: group with no limit is judged on the member groups it reaches" {
  pins "$H" "$H1" "$H2" "$E"
  ARGS=(-i inventory/hosts.ini router-deploy.yml)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"router on zagros_dev_hosts would deploy"* ]]
}

@test "a glob limit resolves through the inventory and is judged" {
  pins "$H" "$H1" "$H2" "$E"
  ARGS=(-i inventory/hosts.ini router-deploy.yml -l 'zagros_dev*')
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"router on zagros_dev_hosts would deploy"* ]]
}

@test "a limit file, an unknown host and a template the gate cannot render refuse" {
  ARGS=(-i inventory/hosts.ini router-deploy.yml -l @retry.txt)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"limit file @retry.txt"* ]]
  ARGS=(-i inventory/hosts.ini router-deploy.yml -l nosuchhost)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"host nosuchhost is in no inventory"* ]]
  ARGS=(-i inventory/hosts.ini idp-deploy.yml)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"names -e target, which is not given"* ]]
}

# B4: argument forms
@test "-e@file is read and its image variable judged" {
  printf 'target: zagros_dev_hosts\nidp_image: "x@sha256:%s"\n' "$E" > "$A/vars.yml"
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -e@vars.yml)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"would deploy sha256:$E"* ]]
  ARGS=(-i inventory/hosts.ini idp-deploy.yml --extra-vars=@vars.yml)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"would deploy sha256:$E"* ]]
}

@test "-eVAR=value attached is judged" {
  ARGS=(-i inventory/hosts.ini idp-deploy.yml -etarget=zagros_dev_hosts "-eidp_image=x@sha256:$E")
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"would deploy sha256:$E"* ]]
}

@test "--inventory=, --inventory and -iPATH are inventories, never the playbook" {
  pins "$H" "$H1" "$H2" "$E"
  for form in "--inventory=inventory/hosts.ini" "-iinventory/hosts.ini"; do
    ARGS=("$form" router-deploy.yml -l dev-01)
    run_gate
    [ "$status" -ne 0 ]
    [[ "$output" == *"router on zagros_dev_hosts would deploy"* ]]
  done
  ARGS=(--inventory inventory/hosts.ini router-deploy.yml -l dev-01)
  run_gate
  [ "$status" -ne 0 ]
  [[ "$output" == *"router on zagros_dev_hosts would deploy"* ]]
}
