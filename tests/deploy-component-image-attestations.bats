#!/usr/bin/env bats
# deploy-component.sh checks a pinned image's provenance and SBOM through goatbuilder's
# image-attestations verb (ADR 1324 decision 12). The check is report-only: a digest that
# does not verify is a warning, and a check that cannot run (no goatbuilder, or one too old
# to know the verb) is a warning that the attestations were NOT CHECKED. Neither stops the
# deploy. Every host and credential command is stubbed; nothing here contacts a goatnet.
REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/.." && pwd)"
REF="example/widget@sha256:7e577e577e577e577e577e577e577e577e577e577e577e577e577e577e577e57"

setup() {
  command -v python3 >/dev/null || skip "python3 not installed"
  python3 -c 'import yaml' 2>/dev/null || skip "PyYAML not installed"
  FIXTURE="$BATS_TEST_TMPDIR/repo"
  STUBS="$BATS_TEST_TMPDIR/stubs"
  BIN="$BATS_TEST_TMPDIR/bin"
  mkdir -p "$FIXTURE/ops/scripts" "$FIXTURE/ops/pins" "$FIXTURE/ops/release" \
    "$FIXTURE/ops/ansible/group_vars/test_hosts" "$FIXTURE/ops/ansible/inventory" "$STUBS" "$BIN"
  cp "$REPO_ROOT/ops/release/ladder_gate.py" "$FIXTURE/ops/release/"
  cp "$REPO_ROOT/ops/scripts/deploy-component.sh" "$REPO_ROOT/ops/scripts/served-payloads.py" \
    "$REPO_ROOT/ops/scripts/fresh-source.sh" "$FIXTURE/ops/scripts/"
  printf 'print("ok: signature valid")\n' > "$FIXTURE/ops/pins/generate-pins.py"
  cat > "$FIXTURE/ops/pins/fleet-pins.yaml" <<YAML
goatnets:
  test_site:
    members: [test_hosts]
components:
  widget:
    var: widget_image
    image_workflow: .github/workflows/widget-image.yml
    fleet: $REF
    deploy_playbook: widget-deploy.yml
YAML
  echo "widget_image: \"$REF\"" > "$FIXTURE/ops/ansible/group_vars/test_hosts/pins.yml"
  echo 'hosts: "{{ target }}"' > "$FIXTURE/ops/ansible/widget-deploy.yml"
  echo 'hosts: "{{ target | mandatory }}"' > "$FIXTURE/ops/ansible/ghcr-pull-preflight.yml"
  # --node is checked against the base inventory: the node is a host of the group.
  printf '[test_hosts]\nhost-a\n' > "$FIXTURE/ops/ansible/inventory/mgmt-hosts.ini"
  printf '#!/usr/bin/env bash\nprintf "Profile: x\\nManagement: Disconnected\\n"\n' > "$BIN/netbird"
  # with-aws: logs "ghcr <args>" for the image read and "play <args>" for the play.
  # The Nth read's outcome is line N of $STUBS/ghcr (the last line past the end):
  # ok | refused | unreachable | error (an ERROR! with no line the run quotes) | ninth (host-1
  # unreachable, host-9 refused: a recap longer than eight rows) | mixed (host-a refused,
  # host-b unreachable).
  cat > "$FIXTURE/ops/scripts/with-aws" <<'SH'
#!/usr/bin/env bash
shift 2
case "$1" in
  ansible-inventory) cat "$STUBS/inventory"; exit 0 ;;
  ansible) cat "$STUBS/rows"; exit 0 ;;
  ../scripts/ansible-preflight.sh)
    if printf '%s\n' "$@" | grep -qx ghcr-pull-preflight.yml; then
      echo "ghcr $*" >> "$STUBS/calls"
      n="$(grep -c '^ghcr ' "$STUBS/calls")"
      outcome="$(sed -n "${n}p" "$STUBS/ghcr" 2>/dev/null)"; [ -n "$outcome" ] || outcome="$(tail -1 "$STUBS/ghcr" 2>/dev/null)"
      case "${outcome:-ok}" in
        refused) printf 'fatal: [host-a]: FAILED! => {"msg": "GB-683: host-a cannot read %s from ghcr.io (denied)."}\nPLAY RECAP\nhost-a : ok=2 changed=0 unreachable=0 failed=1\n' "$REF"; exit 2 ;;
        unreachable) printf 'fatal: [host-b]: UNREACHABLE! => {"msg": "Connection timed out"}\nPLAY RECAP\nhost-a : ok=3 changed=0 unreachable=0 failed=0\nhost-b : ok=0 changed=0 unreachable=1 failed=0\n'; exit 4 ;;
        error) printf 'ERROR! the playbook could not be loaded\n'; exit 1 ;;
        mixed) printf 'fatal: [host-a]: FAILED! => {"msg": "GB-683: host-a cannot read %s from ghcr.io (denied)."}\nfatal: [host-b]: UNREACHABLE! => {"msg": "Connection timed out"}\nPLAY RECAP\nhost-a : ok=2 changed=0 unreachable=0 failed=1\nhost-b : ok=0 changed=0 unreachable=1 failed=0\n' "$REF"; exit 2 ;;
        ninth) printf 'fatal: [host-1]: UNREACHABLE! => {"msg": "Connection timed out"}\nfatal: [host-9]: FAILED! => {"msg": "GB-683: host-9 cannot read %s from ghcr.io (denied)."}\nPLAY RECAP\n' "$REF"
          printf 'host-1 : ok=0 changed=0 unreachable=1 failed=0\n'
          for h in 2 3 4 5 6 7 8; do printf 'host-%s : ok=3 changed=0 unreachable=0 failed=0\n' "$h"; done
          printf 'host-9 : ok=2 changed=0 unreachable=0 failed=1\n'; exit 2 ;;
        *) printf 'PLAY RECAP\nhost-a : ok=3 changed=0 unreachable=0 failed=0\n'; exit 0 ;;
      esac
    fi
    echo "play $*" >> "$STUBS/calls"
    printf 'PLAY RECAP\nhost-a : ok=1 changed=1 unreachable=0 failed=0\n'; exit 0 ;;
  *) exit 91 ;;
esac
SH
  chmod +x "$FIXTURE/ops/scripts/"* "$BIN/netbird"
  printf '%s\n' '{"test_hosts":{"hosts":["host-a"]},"_meta":{"hostvars":{"host-a":{"router_role":"A"}}}}' > "$STUBS/inventory"
  printf 'host-a | CHANGED | rc=0 >> {"ref":"%s","action":"deploy"}\n' "$REF" > "$STUBS/rows"
}

commit_fixture() {
  git -C "$FIXTURE" init -q
  git -C "$FIXTURE" add -A
  git -C "$FIXTURE" -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -q -m fixture
}

deploy() {
  commit_fixture
  cd "$FIXTURE" || return
  run env PATH="$BIN:$PATH" STUBS="$STUBS" GOATBUILDER_BIN="${GB_UNDER_TEST:-$BIN/goatbuilder}" REF="$REF" GOAT_DEPLOY_LOG_DIR="$BATS_TEST_TMPDIR" \
    GOAT_DOOR_RETRY_PAUSE=0 GOAT_FRESH_SOURCE_TRUNK="$(git -C "$FIXTURE" rev-parse HEAD)" \
    "${BASH_UNDER_TEST:-/bin/bash}" ./ops/scripts/deploy-component.sh widget --goatnet test_site "$@"
}

kinds() { [ -f "$STUBS/calls" ] && cut -d' ' -f1 "$STUBS/calls" | tr '\n' ' '; }

# A goatbuilder stub: prints $STUBS/gb-out and exits with $STUBS/gb-rc.
gb_stub() {
  printf '%s\n' "$1" > "$STUBS/gb-out"; echo "$2" > "$STUBS/gb-rc"
  printf '#!/usr/bin/env bash\ncat "$STUBS/gb-out"\nexit "$(cat "$STUBS/gb-rc")"\n' > "$BIN/goatbuilder"
  chmod +x "$BIN/goatbuilder"
}

@test "with no goatbuilder here, the attestations are NOT CHECKED, and the play runs" {
  GB_UNDER_TEST="$BATS_TEST_TMPDIR/no-such-goatbuilder" deploy
  [ "$status" -eq 0 ]
  [[ "$output" == *"goatbuilder-warning: attestations NOT CHECKED (report-only, the deploy goes on)"* ]]
  [[ "$output" != *"GB-678 REFUSE"* ]]
  [ "$(kinds)" = "ghcr play " ]
}

@test "a goatbuilder too old to know the verb (exit 2) is NOT CHECKED, and the play runs" {
  gb_stub "error: unrecognized subcommand 'image-attestations'" 2
  deploy
  [ "$status" -eq 0 ]
  [[ "$output" == *"attestations NOT CHECKED"*"unrecognized subcommand 'image-attestations'"* ]]
  [[ "$output" != *"GB-678 REFUSE"* ]]
  [ "$(kinds)" = "ghcr play " ]
}

@test "a dry run with a goatbuilder too old to know the verb is not refused" {
  gb_stub "error: unrecognized subcommand 'image-attestations'" 2
  deploy --dry-run
  [ "$status" -eq 0 ]
  [[ "$output" == *"attestations NOT CHECKED"* ]]
  [[ "$output" != *"would refuse"*"image-attestations"* ]]
}

@test "a digest that does not verify is a warning, and the play runs" {
  gb_stub "warning WARNING, report-only: GB-678: example/widget@sha256:7e57: no provenance attestation" 0
  deploy
  [ "$status" -eq 0 ]
  [[ "$output" == *"goatbuilder-warning: attestations: WARNING, report-only: GB-678: example/widget"* ]]
  [ "$(kinds)" = "ghcr play " ]
}

@test "a digest that verifies is noted, and the play runs" {
  gb_stub "ok example/widget@sha256:7e57: provenance and SBOM verify" 0
  deploy
  [ "$status" -eq 0 ]
  [[ "$output" == *"attestations verified: example/widget@sha256:7e57: provenance and SBOM verify"* ]]
  [ "$(kinds)" = "ghcr play " ]
}
