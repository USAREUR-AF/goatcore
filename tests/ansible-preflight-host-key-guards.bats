#!/usr/bin/env bats
# SPDX-License-Identifier: Apache-2.0
#
# ansible-preflight.sh keeps every play on the goatnet's host-key pin: an
# ANSIBLE_SSH_ARGS that replaces ansible.cfg's ssh_args must, as ssh itself reads
# it (ssh -G, where an option's first value wins), still check host keys strictly
# against GOAT_KNOWN_HOSTS alone; an inventory or its vars may not set
# ansible_ssh_args, KnownHostsCommand or HostKeyAlias. A lab's own run may. The
# guards are loaded out of the real script so the test cannot drift.

setup() {
  command -v ssh >/dev/null || skip "no ssh client"
  SCRIPT="$BATS_TEST_DIRNAME/../ops/scripts/ansible-preflight.sh"
  GUARDS="$BATS_TEST_TMPDIR/guards.sh"
  { sed -n '/^goat_ssh_args_guard() {/,/^}/p' "$SCRIPT"; sed -n '/^goat_mesh_peer_check() {/,/^}/p' "$SCRIPT"; sed -n '/^goat_ssh_client_guard() {/,/^}/p' "$SCRIPT"; } > "$GUARDS"
  grep -q '^goat_ssh_args_guard()' "$GUARDS" && grep -q '^goat_mesh_peer_check()' "$GUARDS"
  KH=/o/inventory/zagros/known_hosts
  R="$BATS_TEST_TMPDIR/repo"
  mkdir -p "$R/ops/ansible/group_vars/zagros_hosts" "$R/ops/ansible/inventory"
  printf '[zagros_hosts]\nmgmt-a ansible_host=192.0.2.10\n' > "$R/ops/ansible/inventory/hosts.ini"
}

ssh_args() {
  run env -i PATH="$PATH" HOME="$BATS_TEST_TMPDIR" GOAT_KNOWN_HOSTS="$KH" ANSIBLE_SSH_ARGS="$1" GOAT_LAB_RUN="${2:-0}" \
    bash -c '. "$1"; goat_ssh_args_guard && echo passed' _ "$GUARDS"
}

@test "an ANSIBLE_SSH_ARGS that keeps the pin passes" {
  ssh_args "-o StrictHostKeyChecking=yes -o UserKnownHostsFile=$KH -o GlobalKnownHostsFile=/dev/null -o KnownHostsCommand=none -o VerifyHostKeyDNS=no -o UpdateHostKeys=no"
  [ "$status" -eq 0 ]
  [[ "$output" == *passed* ]]
}

@test "ANSIBLE_SSH_ARGS that leave a KnownHostsCommand, DNS keys or host-key updates open, or name a config, are refused" {
  pin="-o StrictHostKeyChecking=yes -o UserKnownHostsFile=$KH -o GlobalKnownHostsFile=/dev/null"
  ssh_args "$pin"
  [ "$status" -ne 0 ]
  ssh_args "$pin -o KnownHostsCommand=none -o VerifyHostKeyDNS=no"
  [ "$status" -ne 0 ]
  ssh_args "-F /dev/null $pin -o KnownHostsCommand=none -o VerifyHostKeyDNS=no -o UpdateHostKeys=no"
  [ "$status" -ne 0 ]
  [[ "$output" == *"-F"* ]]
  # -F in a cluster of flags is still a config of its own.
  ssh_args "-qF /dev/null $pin -o KnownHostsCommand=none -o VerifyHostKeyDNS=no -o UpdateHostKeys=no"
  [ "$status" -ne 0 ]
  [[ "$output" == *"-F"* ]]
  # Only VerifyHostKeyDNS left open.
  ssh_args "$pin -o KnownHostsCommand=none -o UpdateHostKeys=no"
  [ "$status" -ne 0 ]
  # Split as ansible splits it: an escaped space makes one word, so the
  # KnownHostsCommand=none inside it is no option at all.
  ssh_args "-o SetEnv=Z=1\\ -oKnownHostsCommand=none $pin -o VerifyHostKeyDNS=no -o UpdateHostKeys=no"
  [ "$status" -ne 0 ]
  # An option whose value merely contains F is not a config.
  ssh_args "-oForwardAgent=no $pin -o KnownHostsCommand=none -o VerifyHostKeyDNS=no -o UpdateHostKeys=no"
  [ "$status" -eq 0 ]
}

@test "the first value of an option is what ssh uses, and a later yes does not save a no" {
  ssh_args "-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$KH -o GlobalKnownHostsFile=/dev/null"
  [ "$status" -ne 0 ]
  [[ "$output" == *GB-457* ]]
}

@test "the global known_hosts, a KnownHostsCommand or a HostKeyAlias is refused" {
  ssh_args "-o StrictHostKeyChecking=yes -o UserKnownHostsFile=$KH"
  [ "$status" -ne 0 ]
  ssh_args "-o StrictHostKeyChecking=yes -o UserKnownHostsFile=$KH -o GlobalKnownHostsFile=/dev/null -o KnownHostsCommand=/bin/true"
  [ "$status" -ne 0 ]
  ssh_args "-o StrictHostKeyChecking=yes -o UserKnownHostsFile=$KH -o GlobalKnownHostsFile=/dev/null -o HostKeyAlias=other"
  [ "$status" -ne 0 ]
}

@test "a lab's own run may set it" {
  ssh_args "-o StrictHostKeyChecking=no" 1
  [ "$status" -eq 0 ]
}

inventory() {
  run env -i PATH="$PATH" HOME="$BATS_TEST_TMPDIR" REPO_ROOT="$R" GOAT_LAB_RUN="${1:-0}" ANSIBLE_SSH_COMMON_ARGS="${2:-}" \
    bash -c 'cd "$2/ops/ansible"; . "$1"; goat_mesh_peer_check -i inventory/hosts.ini site.yml && echo passed' _ "$GUARDS" "$R"
}

@test "an inventory with no ssh override passes" {
  inventory
  [ "$status" -eq 0 ]
  [[ "$output" == *passed* ]]
}

@test "ansible_ssh_args or KnownHostsCommand in an inventory, its vars or the environment is refused" {
  printf 'mgmt-b ansible_host=192.0.2.11 ansible_ssh_args="-o StrictHostKeyChecking=no"\n' >> "$R/ops/ansible/inventory/hosts.ini"
  inventory
  [ "$status" -ne 0 ]
  [[ "$output" == *GB-457* ]]
  [[ "$output" == *hosts.ini* ]]
  inventory 1
  [ "$status" -eq 0 ]
  sed -i '$d' "$R/ops/ansible/inventory/hosts.ini"
  printf 'ansible_ssh_common_args: "-o KnownHostsCommand=/bin/true"\n' > "$R/ops/ansible/group_vars/zagros_hosts/ssh.yaml"
  inventory
  [ "$status" -ne 0 ]
  rm "$R/ops/ansible/group_vars/zagros_hosts/ssh.yaml"
  inventory 0 "-o HostKeyAlias=other"
  [ "$status" -ne 0 ]
  [[ "$output" == *ANSIBLE_SSH_COMMON_ARGS* ]]
}

@test "an -e @file of vars that sets ansible_ssh_args is refused" {
  printf 'ansible_ssh_args: "-o StrictHostKeyChecking=no"\n' > "$BATS_TEST_TMPDIR/extra.yml"
  run env -i PATH="$PATH" HOME="$BATS_TEST_TMPDIR" REPO_ROOT="$R" \
    bash -c 'cd "$2/ops/ansible"; . "$1"; goat_mesh_peer_check -i inventory/hosts.ini -e "@$3" site.yml && echo passed' _ "$GUARDS" "$R" "$BATS_TEST_TMPDIR/extra.yml"
  [ "$status" -ne 0 ]
  [[ "$output" == *GB-457* ]]
  [[ "$output" == *extra.yml* ]]
}

@test "with no -i, the inventory ansible.cfg names is the one scanned" {
  printf '[defaults]\ninventory = inventory/cfg.ini\n' > "$R/ops/ansible/ansible.cfg"
  printf '[g]\nx ansible_host=192.0.2.12 ansible_ssh_args="-o StrictHostKeyChecking=no"\n' > "$R/ops/ansible/inventory/cfg.ini"
  run env -i PATH="$PATH" HOME="$BATS_TEST_TMPDIR" REPO_ROOT="$R" bash -c 'cd "$2/ops/ansible"; . "$1"; goat_mesh_peer_check site.yml && echo passed' _ "$GUARDS" "$R"
  [ "$status" -ne 0 ]
  [[ "$output" == *cfg.ini* ]]
}

@test "a lab's run on an inventory that records NetBird peers is refused" {
  printf 'mgmt-b ansible_host=100.127.0.11 netbird_peer_id=pb\n' >> "$R/ops/ansible/inventory/hosts.ini"
  inventory 1
  [ "$status" -ne 0 ]
  [[ "$output" == *"records NetBird peers"* ]]
}

# A stand-in ssh: its version from SSH_STUB_V, and for -G the lines in SSH_STUB_G.
stub_ssh() {
  mkdir -p "$BATS_TEST_TMPDIR/bin"
  cat > "$BATS_TEST_TMPDIR/bin/ssh" <<'SH'
#!/usr/bin/env bash
case "$1" in
  -V) echo "${SSH_STUB_V:-OpenSSH_9.6p1 Ubuntu-3ubuntu13, OpenSSL 3.0.13 30 Jan 2024}" >&2 ;;
  -G) printf 'hostname x\n%b' "${SSH_STUB_G:-}" ;;
esac
SH
  chmod +x "$BATS_TEST_TMPDIR/bin/ssh"
}

client() {
  stub_ssh
  run env -i PATH="$BATS_TEST_TMPDIR/bin:$PATH" HOME="$BATS_TEST_TMPDIR/home" REPO_ROOT="$R" GOAT_LAB_RUN="${2:-0}" \
    SSH_STUB_V="${SSH_STUB_V:-}" SSH_STUB_G="${SSH_STUB_G:-}" ${1:+ANSIBLE_CONFIG="$1"} \
    bash -c '. "$1"; goat_ssh_client_guard && echo "passed $ANSIBLE_CONFIG"' _ "$GUARDS"
}

@test "the plays read this tree's ansible.cfg and no other" {
  printf '[defaults]\n' > "$R/ops/ansible/ansible.cfg"
  mkdir -p "$BATS_TEST_TMPDIR/home/.ssh"
  client
  [ "$status" -eq 0 ]
  [[ "$output" == *"passed $R/ops/ansible/ansible.cfg"* ]]
  client "$BATS_TEST_TMPDIR/other.cfg"
  [ "$status" -ne 0 ]
  [[ "$output" == *"ANSIBLE_CONFIG names"* ]]
}

@test "an ssh older than OpenSSH 8.5 is refused" {
  printf '[defaults]\n' > "$R/ops/ansible/ansible.cfg"
  SSH_STUB_V="OpenSSH_8.4p1 Debian-5, OpenSSL 1.1.1" client
  [ "$status" -ne 0 ]
  [[ "$output" == *"OpenSSH 8.5"* ]]
  SSH_STUB_V="OpenSSH_8.5p1, OpenSSL 1.1.1" client
  [ "$status" -eq 0 ]
}

@test "an operator ssh config that checks every host's key under another name is refused" {
  printf '[defaults]\n' > "$R/ops/ansible/ansible.cfg"
  SSH_STUB_G='hostkeyalias anything\n' client
  [ "$status" -ne 0 ]
  [[ "$output" == *"HostKeyAlias"* ]]
  client "" 1
  [ "$status" -eq 0 ]
}

@test "a quoted key, an inline -e, vars beside the inventory or paramiko are refused" {
  mkdir -p "$R/ops/ansible/inventory/zagros/group_vars"
  printf '[g]\nx ansible_host=192.0.2.13\n' > "$R/ops/ansible/inventory/zagros/hosts.ini"
  g() { env -i PATH="$PATH" HOME="$BATS_TEST_TMPDIR" REPO_ROOT="$R" bash -c 'cd "$2/ops/ansible"; . "$1"; shift 2; goat_mesh_peer_check "$@" && echo passed' _ "$GUARDS" "$R" "$@"; }
  run g -i inventory/zagros/hosts.ini site.yml
  [ "$status" -eq 0 ]
  printf '"ansible_ssh_args": "-o StrictHostKeyChecking=no"\n' > "$R/ops/ansible/inventory/zagros/group_vars/all.yml"
  run g -i inventory/zagros/hosts.ini site.yml
  [ "$status" -ne 0 ]
  [[ "$output" == *GB-457* ]]
  : > "$R/ops/ansible/inventory/zagros/group_vars/all.yml"
  run g -i inventory/zagros/hosts.ini -e 'ansible_ssh_args=-oStrictHostKeyChecking=no' site.yml
  [ "$status" -ne 0 ]
  [[ "$output" == *"-e: "* ]]
  run g -i inventory/zagros/hosts.ini -c paramiko site.yml
  [ "$status" -ne 0 ]
  [[ "$output" == *paramiko* ]]
  run g -i inventory/zagros/hosts.ini -c ansible.netcommon.libssh site.yml
  [ "$status" -ne 0 ]
  run g -i inventory/zagros/hosts.ini -e ansible_connection=ansible.builtin.paramiko_ssh site.yml
  [ "$status" -ne 0 ]
  run g -i inventory/zagros/hosts.ini -e 'ansible_ssh_common_args=-o VerifyHostKeyDNS=yes' site.yml
  [ "$status" -ne 0 ]
  run g -i inventory/zagros/hosts.ini -e ansible_connection=ansible.netcommon.network_cli site.yml
  [ "$status" -ne 0 ]
  # The phone join's own ssh config, named in its generated inventory, is allowed:
  # ansible.cfg's options come first on ssh's command line and win.
  run g -i inventory/zagros/hosts.ini -e 'ansible_ssh_common_args=-F "/state/phone.ssh"' site.yml
  [ "$status" -eq 0 ]
  run g -i inventory/zagros/hosts.ini -e ansible_connection=ansible.netcommon.netconf site.yml
  [ "$status" -ne 0 ]
  run g -i inventory/zagros/hosts.ini -e 'ansible_ssh_common_args=-o UpdateHostKeys=yes' site.yml
  [ "$status" -ne 0 ]
  printf 'ansible_connection: >-\n  paramiko\n' > "$R/ops/ansible/inventory/zagros/group_vars/all.yml"
  run g -i inventory/zagros/hosts.ini site.yml
  [ "$status" -ne 0 ]
  printf 'ansible_connection: ssh\n' > "$R/ops/ansible/inventory/zagros/group_vars/all.yml"
  run g -i inventory/zagros/hosts.ini site.yml
  [ "$status" -eq 0 ]
  # Several lines that each name ssh (a goatnet's mgmt-hosts.ini does): each judged alone.
  printf '[g]\nx ansible_host=192.0.2.13 ansible_connection=ssh\n[h]\ny ansible_host=192.0.2.14 ansible_connection=ssh\n' > "$R/ops/ansible/inventory/zagros/hosts.ini"
  run g -i inventory/zagros/hosts.ini site.yml
  [ "$status" -eq 0 ]
  printf '[g]\nx ansible_host=192.0.2.13\n' > "$R/ops/ansible/inventory/zagros/hosts.ini"
  : > "$R/ops/ansible/inventory/zagros/group_vars/all.yml"
  # A relay inventory reached over SSM (generate-relays.sh) is not ssh at all.
  run g -i inventory/zagros/hosts.ini -e ansible_connection=community.aws.aws_ssm site.yml
  [ "$status" -eq 0 ]
  run g -i inventory/zagros/hosts.ini -c local -e ansible_connection=local site.yml
  [ "$status" -eq 0 ]
  run g -i inventory/zagros/hosts.ini -e 'ansible_ssh_common_args=-o ProxyJump=192.0.2.1' site.yml
  [ "$status" -eq 0 ]
}
