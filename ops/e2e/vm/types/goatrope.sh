# shellcheck shell=bash disable=SC2034 # read by ops/e2e/vm/run.sh
# goatrope (design section 3.8, the goatrope type): a machine that taps a link and does
# more with what it sees than record it. In this row that is decode-and-send: a [[send]]
# keeps the UDP datagrams its match names from the tap port and forwards each payload to
# a destination reached over the management interface. A relay is not part of the type
# (join-node refuses one), so the machine still never sends a frame on its tap port.
#
# The machine listens on one wired port, tap0, as on a switch's mirror port, and its
# declaration is the one goatrope's own play takes: `tap`, `goatrope_record` and the
# send as `goatrope_extra_toml`. Phase 13 installs goatrope from its published release,
# the archive verified on the operator's machine against the public fleet-pins row, and
# its play run from that archive (`release.play`).
#
# The refusals, from join-node --dry-run before any phase: no role beyond the tap (no
# [[send]] and no [[decode]]), a [tap] table in the extra TOML (the tap is declared once,
# in `tap`), a [relay], and extra TOML that does not parse.
#
# The link: tap0 is a QEMU hub that also holds two far ends, a and b, on this machine
# (vm.sh VM_TAP_FAREND, ops/e2e/vm/tap-farend.py). A numbered feed of UDP datagrams sent
# from end 1a is counted where the send delivers it: on the runner, which the VM reaches
# as 10.0.2.2 through QEMU's user networking on mgmt0 (ops/e2e/vm/udp-feed.py).
VM_TAPS=1
# The far ends of hub 1 and the send's destination: loopback UDP ports from a free base.
VM_TAP_FAREND="$(python3 -c '
import socket
for base in range(41000, 60000, 100):
    try:
        ss = []
        for p in [base + 10 + e for e in range(4)] + [base + 90]:
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(("127.0.0.1", p)); ss.append(s)
    except OSError:
        continue
    print(base); break
')"
SEND_SINK=$((VM_TAP_FAREND + 90))
# The datagrams' UDP port on the link, which the send's match names.
SEND_PORT=40200
FEED=(python3 "$HERE/udp-feed.py" "$VM_TAP_FAREND" --from 1a --port "$SEND_PORT" --sink "$SEND_SINK")

# goatrope at the public fleet-pins row, as a goatnet that opts in to it runs it.
GOATROPE_PIN="USAREUR-AF/goatrope@goatrope-v0.4.1@sha256:469be7448b4d92120eeb903b19fbd7cf018601e603f7c8cadc342635526bf507"
GOATROPE_ARCHIVE="goatrope-0.4.1.tar.gz"
PUBLIC="goatrope"
OPT_IN="goatrope"
# The type requires an encrypted root, which the checkout cannot show: UNKNOWN.
DOCTOR_CHECKOUT_EXIT=1
DOCTOR_CHECKOUT_SAYS=("UNKNOWN — goatrope requires an encrypted root")

# gr_declaration <extra TOML>: the machine's host_vars, with that as goatrope_extra_toml.
gr_declaration() {
  printf '%s\n' "platform_family: small-computer
tap:
  mode: listen
  source: mirror-port
  ports: [tap0]
  management: mgmt0
goatrope_record:
  ports: [tap0]
  filter: \"\"
  file_mb: 5
  files: 4
tap_watchdog_module: i6300esb
goatrope_extra_toml: |"
  printf '%s\n' "$1" | sed 's/^/  /'
}
SEND_TOML="[[send]]
name = \"link-feed\"
port = \"tap0\"
match = { protocol = \"udp\", dst_port = $SEND_PORT }
to = [\"udp://10.0.2.2:$SEND_SINK\"]"
HOST_VARS="$(gr_declaration "$SEND_TOML")"
GR_NO_ROLE="$(gr_declaration "# no send and no decoder: only the tap")"
GR_EXTRA_TAP="$(gr_declaration "[tap]
mode = \"inline\"

$SEND_TOML")"
# A relay goatrope itself accepts (its own example, on documentation addresses): the
# refusal is goatbuilder's, because a relay is not part of the type.
GR_EXTRA_RELAY="$(gr_declaration "$SEND_TOML

[relay]
remote_interface = \"wt0\"
link_interface = \"tap1\"
link_address = \"192.0.2.50/24\"
allow = [{ direction = \"both\", protocol = \"udp\", remote = \"203.0.113.20\", listen_port = 40000, target = \"192.0.2.10\", target_port = 40000 }]")"
GR_BAD_TOML="$(gr_declaration "[[send]]
name = \"link-feed\"
port = tap0")"

# The machine's declaration, changed in the goatnet's repository as a person would.
gr_declare() {
  printf '%s\n' "$2" > "$CLONE/ops/ansible/host_vars/$NODE.yml"
  git -C "$CLONE" -c user.name="vm harness" -c user.email=vm@localhost -c commit.gpgsign=false commit -q -am "vm harness: $1"
  git -C "$CLONE" push -q origin HEAD:main
  echo "declared: $1"
}

# Phase 13, and the play's own output, which goatbuilder keeps in the run's logs.
join_13() {
  local rc=0 f
  "${JOIN[@]}" --from 13 --to 13 || rc=$?
  for f in "$(find "$HOME/.goat/state/runs" -maxdepth 1 -mindepth 1 | sort | tail -1)"/logs/*-13.log; do cat "$f"; done
  return "$rc"
}

# What Ansible said of the task that runs `goatrope deploy`: changed, or ok when the
# machine already matched.
gr_deploy_was() {
  local f
  f="$(find "$HOME/.goat/state/runs" -maxdepth 1 -mindepth 1 | sort | tail -1)"
  cat "$f"/logs/*-13.log | awk 'p && NF {print "goatrope deploy task: " $1; exit} /^TASK \[goatrope-tap : goatrope-tap \| goatrope deploy\]/ {p=1}'
}

# The release installed, the tools goatrope runs, and goatrope's own comparison of the
# machine with its declaration.
# shellcheck disable=SC2016 # it runs on the VM
gr_check() {
  vm_ssh 'set -e
cat "$(dirname "$(readlink -e /opt/goat/releases/goatrope/current)")/.ref"; echo
dpkg-query -W -f "\${Package} \${Status}\n" tcpdump ethtool
sudo goatrope check; rc=$?; sudo goatrope status; exit $rc'
}

# The send's process: the same one before and after a phase 13 that changes nothing.
# shellcheck disable=SC2016 # it runs on the VM
gr_send_pid() { vm_ssh 'echo "send pid: $(systemctl show -p MainPID --value goatrope-send@link-feed.service)"'; }
gr_same_send() {
  local now
  now="$(gr_send_pid)"
  echo "$now; before: $SEND_PID_BEFORE"
  [ -n "$SEND_PID_BEFORE" ] && [ "$now" = "$SEND_PID_BEFORE" ] && [ "$now" != "send pid: 0" ] && echo "the send was left alone"
}

gr_left_alone() { gr_deploy_was; gr_same_send; }

# The machine forwards what it reads from tap0 over mgmt0, and sends no frame on tap0
# while it does: tap0's transmit counter before and after a feed.
# shellcheck disable=SC2016 # it runs on the VM
gr_silent() {
  local a b
  a="$(vm_ssh 'cat /sys/class/net/tap0/statistics/tx_packets')" || return 1
  "${FEED[@]}" --count 500 || return 1
  sleep 30
  b="$(vm_ssh 'cat /sys/class/net/tap0/statistics/tx_packets')" || return 1
  echo "frames sent by tap0: before $a, after $b"
  [ "$a" = "$b" ] && echo "no frame sent"
}

type_cases() {
  # GB-605, from the checkout, before any phase: each names what is wrong.
  gr_declare "no role beyond the tap" "$GR_NO_ROLE" > /dev/null
  step refused-no-role 1 "GB-605" "no role beyond the tap" "!Phase 1 ·" -- "${JOIN[@]}" --dry-run
  gr_declare "a [tap] table in the extra TOML" "$GR_EXTRA_TAP" > /dev/null
  step refused-tap-table 1 "GB-605" "[tap] is rendered by goatrope's play" "!Phase 1 ·" -- "${JOIN[@]}" --dry-run
  gr_declare "a relay" "$GR_EXTRA_RELAY" > /dev/null
  step refused-relay 1 "GB-605" "it declares [relay]" "!Phase 1 ·" -- "${JOIN[@]}" --dry-run
  gr_declare "extra TOML that does not parse" "$GR_BAD_TOML" > /dev/null
  step refused-bad-toml 1 "GB-605" "it is not TOML" "!Phase 1 ·" -- "${JOIN[@]}" --dry-run
  step declared-listen 0 "declared: listen with a send" -- gr_declare "listen with a send" "$HOST_VARS"
  step phase-13 0 "release verified: $GOATROPE_ARCHIVE" "TASK [goatrope | install the tap]" "failed=0" "!fatal:" -- join_13
  step goatrope-installed 0 "goatrope deploy task: changed:" -- gr_deploy_was
  step goatrope-check 0 "$GOATROPE_PIN" "tcpdump install ok installed" "ethtool install ok installed" "matches the declaration" -- gr_check
  # A numbered feed on the mirrored link reaches the send's destination, every datagram.
  step send-reaches-destination 0 "received 500 of them at the send's destination" -- "${FEED[@]}" --count 500
  step listen-sends-nothing 0 "received 500 of them at the send's destination" "no frame sent" -- gr_silent
  # A cloud image's root is not encrypted: that row fails on a machine that is otherwise a goatrope.
  step doctor-live 1 "tap0 in no bridge, and every frame they would send is dropped" \
    "no address on tap0" "a recorder is on the port, not on a bridge" "the root is not encrypted" \
    "decode-and-send: send link-feed on tap0 to 1 destination" "!FAIL  decode-and-send $NODE" \
    "!FAIL  tap $NODE listen" "!FAIL  tap $NODE addresses" "!FAIL  tap $NODE recording" "!FAIL  tap $NODE silent" -- "${DOCTOR[@]}" --live
  SEND_PID_BEFORE="$(gr_send_pid)"
  step phase-13-again 0 "failed=0" "!fatal:" -- join_13
  step goatrope-left-alone 0 "goatrope deploy task: ok:" "the send was left alone" -- gr_left_alone
}
