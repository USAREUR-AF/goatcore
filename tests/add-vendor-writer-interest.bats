#!/usr/bin/env bats
# add-vendor.sh writes the vendor's write rule with its subscriber-interest
# companion (goatcore#3413), and binds the attest-schema companion only where
# the role's seed defines it: zenohd refuses a policy that names an undefined
# rule id, and the seed can come from a role that predates the companion.

setup() {
  REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/.." && pwd)"
  ADD="$REPO_ROOT/ops/ansible/roles/goat-zenoh/files/add-vendor.sh"
  F="$BATS_TEST_TMPDIR"
  printf '##ACL-ORG-REGION write-rules\n##ACL-ORG-REGION subjects\n##ACL-ORG-REGION policies\n##ACL-ORG-REGION storages\n' > "$F/org"
  # Stand-in assembler: writes the --out file the real one would.
  printf '#!/usr/bin/env bash\nwhile [ $# -gt 0 ]; do [ "$1" = --out ] && : > "$2"; shift; done\n' > "$F/assemble"
  chmod +x "$F/assemble"
}

add_acme() {
  run bash "$ADD" --vendor acme --seed "$F/seed" --org "$F/org" --config "$F/live" \
    --assembler "$F/assemble" --storage-parent "$F/storage" --no-reload
  [ "$status" -eq 0 ]
}

@test "the vendor's write rule carries its declare_subscriber egress companion on the same keys" {
  printf 'seed\n' > "$F/seed"
  add_acme
  grep -qF 'id: "trial-peer-w-acme-interest",' "$F/org"
  grep -A4 -F 'id: "trial-peer-w-acme-interest",' "$F/org" | grep -qF 'messages: ["declare_subscriber"],'
  grep -A4 -F 'id: "trial-peer-w-acme-interest",' "$F/org" | grep -qF 'flows: ["egress"],'
  grep -A4 -F 'id: "trial-peer-w-acme-interest",' "$F/org" | grep -qF 'key_exprs: ["acme/**", "volatile/acme/**"],'
}

@test "a seed without the attest-schema companion gets a policy that names only defined rules" {
  printf 'seed\n' > "$F/seed"
  add_acme
  grep -qF 'rules: ["trial-peer-w-acme", "trial-peer-w-acme-interest", "trial-peer-w-attest-schema"],' "$F/org"
}

@test "a seed with the attest-schema companion gets it bound in the vendor's policy" {
  printf '      {\n        id: "trial-peer-w-attest-schema-interest",\n      },\n' > "$F/seed"
  add_acme
  grep -qF 'rules: ["trial-peer-w-acme", "trial-peer-w-acme-interest", "trial-peer-w-attest-schema", "trial-peer-w-attest-schema-interest"],' "$F/org"
}
