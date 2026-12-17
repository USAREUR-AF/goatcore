#!/usr/bin/env bats
# deploy-component.sh confirms the host's name before it writes: every host of the
# run is asked for /etc/hostname over the transport about to be used, and a group
# with a host that differs or does not answer gets no play. The transport is chosen
# over every host the run reads (ops/scripts/lib/host_identity.py). Every host and
# credential command is stubbed; nothing here contacts a goatnet.

REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/.." && pwd)"
DIGEST="sha256:7e577e577e577e577e577e577e577e577e577e577e577e577e577e577e577e57"

setup() {
  command -v python3 >/dev/null || skip "python3 not installed"
  python3 -c 'import yaml' 2>/dev/null || skip "PyYAML not installed"
  unset GOAT_DEPLOY_TRANSPORT_OUT GOAT_MESH_PROBE
  FIXTURE="$BATS_TEST_TMPDIR/repo"; STUBS="$BATS_TEST_TMPDIR/stubs"; BIN="$BATS_TEST_TMPDIR/bin"
  mkdir -p "$FIXTURE/ops/scripts/lib" "$FIXTURE/ops/pins" "$FIXTURE/ops/release" \
    "$FIXTURE/ops/ansible/inventory" "$FIXTURE/ops/ansible/group_vars/test_hosts" "$STUBS" "$BIN"
  cp "$REPO_ROOT/ops/release/ladder_gate.py" "$FIXTURE/ops/release/"
  cp "$REPO_ROOT/ops/scripts/deploy-component.sh" "$REPO_ROOT/ops/scripts/served-payloads.py" \
    "$REPO_ROOT/ops/scripts/fresh-source.sh" "$FIXTURE/ops/scripts/"
  cp "$REPO_ROOT/ops/scripts/lib/host_identity.py" "$FIXTURE/ops/scripts/lib/"
  printf 'print("ok: signature valid")\n' > "$FIXTURE/ops/pins/generate-pins.py"
  cat > "$FIXTURE/ops/pins/fleet-pins.yaml" <<YAML
goatnets:
  test_site:
    members: [test_hosts]
components:
  widget:
    var: widget_image
    rollback_via: play
    fleet: example/widget@$DIGEST
    deploy_playbook: widget-deploy.yml
YAML
  echo "widget_image: \"example/widget@$DIGEST\"" > "$FIXTURE/ops/ansible/group_vars/test_hosts/pins.yml"
  echo 'hosts: "{{ target }}"' > "$FIXTURE/ops/ansible/widget-deploy.yml"
  printf '[test_hosts]\nhost-a ansible_host=192.0.2.1\nhost-b ansible_host=192.0.2.2\n' > "$FIXTURE/ops/ansible/inventory/mgmt-hosts.ini"
  printf '[test_hosts]\nhost-a ansible_host=100.127.0.1\nhost-b ansible_host=100.127.0.2\n' > "$FIXTURE/ops/ansible/inventory/mgmt-hosts-mesh.ini"
  # env-door.sh: this goatnet has a door while $STUBS/has-door exists.
  printf '#!/usr/bin/env bash\n[ -e "$STUBS/has-door" ]\n' > "$FIXTURE/ops/scripts/env-door.sh"
  printf '#!/usr/bin/env bash\necho x >> "$STUBS/door-calls"\n[ ! -e "$STUBS/door-says" ] || { cat "$STUBS/door-says" >&2; exit 1; }\n' > "$FIXTURE/ops/scripts/door-open.sh"
  printf '#!/usr/bin/env bash\nprintf "Profile: x\\nManagement: Disconnected\\n"\n' > "$BIN/netbird"
  # nc: the addresses in $STUBS/up answer.
  printf '#!/usr/bin/env bash\ngrep -qxF "${*: -2:1}" "$STUBS/up"\n' > "$BIN/nc"
  # names: what each host answers, "<host> <its name>"; a host with no line is unreachable.
  cat > "$FIXTURE/ops/scripts/with-aws" <<'SH'
#!/usr/bin/env bash
shift 2
who() { for w in "$@"; do case "$w" in host-a) echo host-a; return ;; esac; done; printf 'host-a\nhost-b\n'; }
case "$1" in
  ansible-inventory) echo '{"test_hosts":{"hosts":["host-a","host-b"]},"_meta":{"hostvars":{}}}' ;;
  ansible)
    case "$*" in
      *GBNAME*)
        echo "names $*" >> "$STUBS/calls"; rc=0
        for h in $(who "$@"); do
          n="$(awk -v h="$h" '$1==h{print $2}' "$STUBS/names")"
          if [ -n "$n" ]; then echo "$h | CHANGED | rc=0 | (stdout) GBNAME $n"; else echo "$h | UNREACHABLE!: no route to GBNAME $h"; rc=4; fi
        done; exit "$rc" ;;
    esac
    echo "read $*" >> "$STUBS/calls"
    for h in $(who "$@"); do echo "$h | CHANGED | rc=0 | (stdout) {\"ref\":\"example/widget@$DIGEST\",\"prior_ref\":\"example/widget@sha256:00\",\"action\":\"deploy\"}"; done ;;
  ../scripts/ansible-preflight.sh) echo "play $*" >> "$STUBS/calls"
    printf 'PLAY RECAP\nhost-a : ok=1 changed=1 unreachable=0 failed=0\n' ;;
  *) exit 91 ;;
esac
SH
  chmod +x "$FIXTURE/ops/scripts/"*.sh "$FIXTURE/ops/scripts/with-aws" "$BIN/"*
  : > "$STUBS/up"; : > "$STUBS/calls"
  printf 'host-a host-a\nhost-b host-b\n' > "$STUBS/names"
  git -C "$FIXTURE" init -q; git -C "$FIXTURE" add -A
  git -C "$FIXTURE" -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -q -m fixture
}

deploy() {
  cd "$FIXTURE" || return
  run env PATH="$BIN:$PATH" STUBS="$STUBS" DIGEST="$DIGEST" GOAT_DEPLOY_LOG_DIR="$BATS_TEST_TMPDIR" GOAT_DOOR_RETRY_PAUSE=0 \
    GOAT_FRESH_SOURCE_TRUNK="$(git -C "$FIXTURE" rev-parse HEAD)" \
    /bin/bash ./ops/scripts/deploy-component.sh widget --goatnet test_site "$@"
}
kinds() { cut -d' ' -f1 "$STUBS/calls" | tr '\n' ' '; }

@test "every host answers on the mesh and gives its own name: the mesh, names before the play and before the ledgers" {
  printf '100.127.0.1\n100.127.0.2\n' > "$STUBS/up"
  deploy
  [ "$status" -eq 0 ]
  [[ "$output" == *"via mesh (this laptop reaches 100.127.0.1:22, 100.127.0.2:22"* ]]
  [ "$(kinds)" = "names play names read " ]
}

@test "the first host answers on the mesh and the second does not: the door, when there is one" {
  echo 100.127.0.1 > "$STUBS/up"; : > "$STUBS/has-door"
  deploy
  [ "$status" -eq 0 ]
  [[ "$output" == *"via door"* ]]
  grep -q '^play .*doors-groupvars.ini' "$STUBS/calls"
}

@test "some hosts answer on the mesh and there is no door: not confirmed, and no host is touched" {
  echo 100.127.0.1 > "$STUBS/up"
  deploy
  [ "$status" -ne 0 ]
  [[ "$output" == *"not confirmed: no answer on the mesh from host-b, and test-site has no door"* ]]
  [ ! -s "$STUBS/calls" ]
  deploy --dry-run
  [ "$status" -eq 1 ]
  [[ "$output" == *"transport: REFUSE"* ]]
}

@test "--node chooses the transport over that machine alone" {
  echo 100.127.0.1 > "$STUBS/up"; : > "$STUBS/has-door"
  deploy --group test_hosts --node host-a
  [ "$status" -eq 0 ]
  [[ "$output" == *"via mesh (this laptop reaches 100.127.0.1:22;"* ]]
  [ ! -e "$STUBS/door-calls" ]
}

@test "a host that gives another name: no play" {
  : > "$STUBS/has-door"; printf 'host-a host-a\nhost-b other-host\n' > "$STUBS/names"
  deploy
  [ "$status" -ne 0 ]
  [[ "$output" == *"host-b: NOT confirmed: the host that answered is named other-host"* ]]
  [[ "$output" == *"its play did not run and nothing changed"* ]]
  ! grep -q '^play' "$STUBS/calls"
}

@test "a host that does not answer: no play" {
  echo 'host-a host-a' > "$STUBS/names"
  deploy
  [ "$status" -ne 0 ]
  [[ "$output" == *"host-b: NOT confirmed: no answer when its name was read"* ]]
  ! grep -q '^play' "$STUBS/calls"
}

@test "verify counts no ledger row from a host that gives another name" {
  printf 'host-a host-a\nhost-b host-a\n' > "$STUBS/names"
  deploy --verify-only
  [ "$status" -ne 0 ]
  [[ "$output" == *"host-a: converged on $DIGEST"* ]]
  [[ "$output" == *"host-b: NOT confirmed: the host that answered is named host-a"* ]]
  [[ "$output" != *"host-b: converged"* ]]
}

@test "a rollback reads and changes nothing on a group with an unconfirmed host" {
  printf 'host-a host-a\nhost-b other-host\n' > "$STUBS/names"
  deploy --play-rollback
  [ "$status" -ne 0 ]
  [[ "$output" == *"nothing rolled back here"* ]]
  [ "$(kinds)" = "names " ]
}

@test "a checkout without the name check deploys nothing" {
  rm "$FIXTURE/ops/scripts/lib/host_identity.py"
  git -C "$FIXTURE" -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -qam "no helper"
  deploy
  [ "$status" -ne 0 ]
  ! grep -q '^play' "$STUBS/calls"
}

@test "a door that does not open says why" {
  : > "$STUBS/has-door"
  echo "door-open: port 1 lands on other-host, not on door-target" > "$STUBS/door-says"
  deploy
  [ "$status" -ne 0 ]
  [[ "$output" == *"door to test-site did not open (tried twice): door-open: port 1 lands on other-host, not on door-target"* ]]
  [ ! -s "$STUBS/calls" ]
}

@test "child groups are read, and a recorded-later address is not asked" {
  printf '[kids]\nhost-c ansible_host=100.127.0.3 ansible_port=2222\nhost-d ansible_host=TBD_D\n[test_hosts:children]\nkids\n' >> "$FIXTURE/ops/ansible/inventory/mgmt-hosts-mesh.ini"
  printf '100.127.0.1\n100.127.0.2\n100.127.0.3\n' > "$STUBS/up"
  run env PATH="$BIN:$PATH" STUBS="$STUBS" python3 "$FIXTURE/ops/scripts/lib/host_identity.py" mesh --ansible-dir "$FIXTURE/ops/ansible" --groups test_hosts
  [ "$status" -eq 0 ]
  [ "$output" = "all	100.127.0.1:22 100.127.0.2:22 100.127.0.3:2222" ]
}
