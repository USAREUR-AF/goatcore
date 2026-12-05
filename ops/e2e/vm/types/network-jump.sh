# shellcheck shell=bash disable=SC2034 # read by ops/e2e/vm/run.sh
# network-jump (ADR 1131): the network-gear jump box. Its play, its role and its
# connector are goatstuff's (ADR 1299), brought into the tree at a pinned commit
# as an assembled tree has them. The machine runs the published connector image,
# pinned by its index digest, and a stand-in console and SSH device from the same
# release run beside it on the machine: the connector dials the console over
# SPIFFE mutual TLS, opens a shell to the device and relays it, and is refused an
# unsupported mode. The SPIFFE material is the stand-in's test CA, not SPIRE's.
#
# The founder harness's network-jump leg (founder.sh --then network-jump) reads
# GOATSTUFF_REF and STAND_IN_IMAGE and still runs the pause image at that commit.
GOATSTUFF_REPO="${GOATSTUFF_REPO:-https://github.com/usareur-af/goatstuff}"
GOATSTUFF_REF=f878cab5cb20d541d1c13baf462ee632980fb1e4
STAND_IN_IMAGE="registry.k8s.io/pause:3.10@sha256:ee6521f290b2168b6e0935a181d4cff9be1ac3f505666ef0e3c98fae8199917a"
# This run's goatstuff, and the connector and stand-in console its release published.
CONNECTOR_GOATSTUFF_REF=85d28ea4c2240a0c0b1e4360e54a5af8e6271a9a
CONNECTOR_IMAGE="ghcr.io/usareur-af/herd-connector:v0.1.0@sha256:bbea961ae52995f3a7223124d345b3a03371271151bb7eae7d5bcc1a4aa3b7bf"
CONSOLE_STUB_IMAGE="ghcr.io/usareur-af/herd-console-stub:v0.1.0@sha256:5ce1d1f006deed864ec787c130c8f516958a9aed4f72ce1a20e7fb113f30a52f"
CONSOLE_ID=spiffe://zagros.example.org/herd/console
CONNECTOR_ID=spiffe://zagros.example.org/herd/connector/zagros
# The stand-in console's container name on the connector's compose network,
# where the connector finds it and the device by name.
STUB_NAME=herd-console-stub
# The platform family: run.sh --family names it; else small-computer on arm64, whose
# doctor --target --live rows then say the VM is not a Pi the builder made, and on
# amd64 the family a Thor is, host-class.
VM_FAMILY="${VM_FAMILY:-$([ "$VM_ARCH" = arm64 ] && echo small-computer || echo host-class)}"
if [ "$VM_FAMILY" = small-computer ]; then
  HOST_VARS="platform_family: small-computer"
  LIVE_EXIT=1; LIVE_SAYS=("small-computer $NODE board" "small-computer $NODE root" "is not on an encrypted device")
else
  HOST_VARS="platform_family: $VM_FAMILY"
  LIVE_EXIT=0; LIVE_SAYS=("no machine of it declares the small-computer family")
fi
# The group does not take the site group's values: phase 13 mints the machine's SPIRE
# join token for <site_id>.<site_dns_zone>, so the group declares both (GB-589).
GROUP_VARS="site_id: zagros
site_dns_zone: zagros.example.org
herd_connector_enabled: true
herd_connector_image: \"$CONNECTOR_IMAGE\"
herd_connector_site: zagros
herd_connector_console_ws_url: wss://$STUB_NAME:8443/ws/gear-connector
herd_connector_console_spiffe_id: $CONSOLE_ID
herd_connector_spiffe_id: $CONNECTOR_ID"
# Phase 13's SPIRE agent reads the goatnet's SPIRE images, which a member group gets
# in its pins.yml: the goatnet's spire and spire-agent rows, kept as this checkout's
# fleet-pins.yaml has them and rendered for the group at their fleet pins (run.sh).
PUBLIC="spire spire-agent"
CONNECTOR_ROW=network-jump-connector-runs
SSH_ROW=network-jump-accepts-only-ssh
ROW_VARS=(network_jump_host="$NODE" has_network_jump_node=true)

type_tree() {
  local clone="$1" src="$WORK/goatstuff"
  git init -q "$src"
  git -C "$src" fetch -q --depth 1 "$GOATSTUFF_REPO" "$CONNECTOR_GOATSTUFF_REF"
  git -C "$src" -c advice.detachedHead=false checkout -q FETCH_HEAD
  [ "$(git -C "$src" rev-parse HEAD)" = "$CONNECTOR_GOATSTUFF_REF" ] || return 1
  cp "$src/ops/ansible/herd-connector-deploy.yml" "$clone/ops/ansible/"
  cp -R "$src/ops/ansible/roles/herd-connector" "$clone/ops/ansible/roles/"
  # Nothing may reach the jump box over the mesh (ADR 1131): join-node finishes
  # it at the address its site declares in the type's own inventory (GB-432),
  # and the mesh inventory has no line for it, as no enrolment wrote one.
  printf '[%s]\n%s ansible_host=%s\n' "$GROUP" "$NODE" "$NODE" > "$clone/ops/ansible/inventory/$SITE-network-jump.ini"
  printf '[%s]\n' "$GROUP" > "$clone/ops/ansible/inventory/mgmt-hosts-mesh.ini"
  # The site declares the LAN path its SPIRE server publishes the attestation
  # port on, and its management (GB-490, GB-491), as a site with a
  # network-jump machine must. This goatnet is one machine: no SPIRE server
  # and no NetBird management run, so phase 13 stops at the SPIRE gate.
  printf 'spire_server_bind_address: 192.0.2.10\npublic_mgmt_fqdn: netbird.zagros.example.org\n' \
    > "$clone/ops/ansible/group_vars/${SITE}_hosts/spire.yml"
}
# type_play: the type's own play, by the command phase 13 runs it with, as the
# plan prints it.
type_play() {
  local cmd
  cmd="$("${JOIN[@]}" --dry-run --from 13 --to 13 2>&1 | sed -n 's/^ok  *cmd  *//p' | grep -F 'herd-connector-deploy.yml' | head -1)"
  [ -n "$cmd" ] || { echo "the plan runs no herd-connector-deploy.yml in phase 13"; return 1; }
  bash -c "$cmd"
}

# connector_material: the stand-in's test CA, the console's and the connector's
# SVIDs, the device's host key and its known_hosts line, and the connector's SSH
# key, at the paths the role reads, owned by the image's user.
connector_material() {
  vm_ssh "sudo STUB=$CONSOLE_STUB_IMAGE CONSOLE=$CONSOLE_ID CONNECTOR=$CONNECTOR_ID NAME=$STUB_NAME sh -eu" <<'VM'
docker pull -q "$STUB"
mkdir -p /var/lib/herd-stub /run/spiffe /etc/herd-connector
docker run --rm -u 0 -v /var/lib/herd-stub:/m "$STUB" gen -dir /m -console-id "$CONSOLE" -connector-id "$CONNECTOR" -target "$NAME:2222"
chown -R 65532:65532 /var/lib/herd-stub
install -o 65532 -g 65532 -m 0444 /var/lib/herd-stub/cert.pem /run/spiffe/cert.pem
install -o 65532 -g 65532 -m 0400 /var/lib/herd-stub/key.pem /run/spiffe/key.pem
install -o 65532 -g 65532 -m 0444 /var/lib/herd-stub/bundle.pem /run/spiffe/spire-bundle.pem
install -o 65532 -g 65532 -m 0400 /var/lib/herd-stub/ssh_key /etc/herd-connector/ssh_key
install -o 65532 -g 65532 -m 0444 /var/lib/herd-stub/known_hosts /etc/herd-connector/known_hosts
cat /etc/herd-connector/known_hosts
VM
}

# console_round_trip: the stand-in console and device on the connector's compose
# network; they wait for the connector's hello, open a shell to the device, read
# it back, have the device close it, and ask for a mode the connector refuses.
console_round_trip() {
  vm_ssh "sudo STUB=$CONSOLE_STUB_IMAGE CONNECTOR=$CONNECTOR_ID NAME=$STUB_NAME sh -eu" <<'VM'
net="$(docker inspect -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}} {{end}}' herd-connector | awk '{print $1}')"
echo "the connector's network: $net"
docker run --rm --name "$NAME" --network "$net" -v /var/lib/herd-stub:/m:ro "$STUB" \
  run -dir /m -connector-id "$CONNECTOR" -listen :8443 -target-listen :2222 -target "$NAME:2222" -timeout 150s
VM
}

type_cases() {
  step connector-material 0 "$STUB_NAME" -- connector_material
  # The SPIRE gate reads the live NetBird policy for every network-jump machine
  # and the server, and this goatnet records no mesh address for them: phase 13
  # stops there, undecided, before it changes the machine.
  step phase-13-spire-gate 1 "Phase 13" "GB-491" "undecided" "!fatal:" -- "${JOIN[@]}" --from 13 --to 13
  step type-play 0 "PLAY RECAP" "!fatal:" -- type_play
  step acceptance 0 "PASS  network-jump-connector-runs" -- acceptance "$CONNECTOR_ROW" "${ROW_VARS[@]}"
  step connector-console 0 "PASS  hello" "PASS  shell round trip" "PASS  unsupported mode refused" "!FAIL" -- console_round_trip
  step connector-log 0 "connected to the console" "session open" "the device closed the session" "refused: mode not supported" -- \
    vm_ssh "sudo docker logs herd-connector 2>&1"
  # The rule broken by hand, on the machine: the row that asks it must fail.
  step connector-stopped-caught 1 "FAIL  network-jump-connector-runs" -- \
    rows_with "$CONNECTOR_ROW" "docker stop herd-connector >/dev/null" "docker start herd-connector >/dev/null"
  step ssh-only 0 "PASS  $SSH_ROW" -- acceptance "$SSH_ROW" "${ROW_VARS[@]}"
  step listener-caught 1 "FAIL  $SSH_ROW" -- \
    rows_with "$SSH_ROW" "nohup python3 -m http.server 8080 >/dev/null 2>&1 & sleep 2" "pkill -f \"http.server 8080\""
  step doctor-live "$LIVE_EXIT" "network-jump at $SITE" "${LIVE_SAYS[@]}" -- "${DOCTOR[@]}" --live
  not_run "network-jump-node-is-on-the-mesh: it reads the mesh, which needs phase 10"
  not_run "the network-jump machine's SPIRE agent (spire-agent-deploy.yml): this goatnet has no SPIRE server and no NetBird management, so phase 13 stops at its gate (GB-491, undecided); the type's play then runs by phase 13's own command"
  not_run "the connector against herd's own console and real gear: a stand-in console and SSH device (herd-console-stub, from the connector's release) run on the machine, and its SPIFFE material is the stand-in's test CA, not SPIRE's"
}

# rows_with <rows> <how to break it> <how to put it back>: the rows, with one rule broken by hand.
rows_with() {
  local rows="$1" rc=0
  vm_ssh "sudo sh -c '$2'"
  acceptance "$rows" "${ROW_VARS[@]}" || rc=$?
  vm_ssh "sudo sh -c '$3'" || true
  return "$rc"
}
