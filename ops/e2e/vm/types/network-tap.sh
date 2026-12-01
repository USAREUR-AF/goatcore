# shellcheck shell=bash disable=SC2034 # read by ops/e2e/vm/run.sh
# network-tap (design section 3.8): a tap with two wired interfaces. Phase 13 installs
# goatrope, the tap's own software, from its published release: the archive verified on
# the operator's machine against this pin (its checksums file's keyless signature, by
# goatrope's release workflow), and its play run from that archive (`release.play`).
# The machine is joined inline, then declared listening and deployed again.
#
# The refusals: no mode, and management on a tap port, before any phase (GB-380); a
# root that is not encrypted, by `doctor --target --live` (a cloud image's is not).
#
# The link: each tap interface is a QEMU hub that also holds two far ends, a and b, on
# this machine (vm.sh VM_TAP_FAREND, ops/e2e/vm/tap-farend.py). A numbered feed sent
# from one end is counted where it arrives, and in the machine's own recording
# (ops/e2e/vm/tap-count.py). Inline, the feed crosses the machine both ways and every
# frame is recorded on tap0, the one bridge port recorded. Listening, the hub stands in
# for the passive tap the declaration names: each port's feed is recorded on that port
# only, nothing reaches the other port, and after the machine powers off the far end
# still gets every frame (the VM stays up as a machine that is off, so its hubs pass
# frames).
VM_TAPS=2
# Two far ends on each of the two hubs: eight loopback UDP ports from a free base.
VM_TAP_FAREND="$(python3 -c '
import socket
for base in range(41000, 60000, 100):
    try:
        ss = []
        for p in [base + 10 * h + e for h in (1, 2) for e in range(4)]:
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(("127.0.0.1", p)); ss.append(s)
    except OSError:
        continue
    print(base); break
')"
FAREND=(python3 "$HERE/tap-farend.py" "$VM_TAP_FAREND" feed)
GOATROPE_PIN="USAREUR-AF/goatrope@goatrope-v0.2.0@sha256:1b8029c6705b95f233454c255fa8d74e4530a6a26bcd4d87e60bb72700aaa194"
GOATROPE_ARCHIVE="goatrope-0.2.0.tar.gz"
COMPONENTS="  goatrope:
    var: goatrope_release
    artifact_type: release
    owns_state: true
    rollback: pin-revert
    fleet: \"$GOATROPE_PIN\"
    release:
      checksums: SHA256SUMS
      files: {amd64: $GOATROPE_ARCHIVE, arm64: $GOATROPE_ARCHIVE}
      signer: https://github.com/USAREUR-AF/goatrope/.github/workflows/release.yml
      play: deploy/ansible/goatrope-deploy.yml"
GROUP_PINS="goatrope_release: \"$GOATROPE_PIN\""
# The type requires an encrypted root, which the checkout cannot show: UNKNOWN.
DOCTOR_CHECKOUT_EXIT=1
DOCTOR_CHECKOUT_SAYS=("UNKNOWN — network-tap requires an encrypted root")
TAP_RECORD="goatrope_record:
  filter: \"\"
  file_mb: 5
  files: 4"
TAP_INLINE="platform_family: small-computer
tap:
  mode: inline
  ports: [tap0, tap1]
  management: mgmt0
$TAP_RECORD
  ports: [tap0]"
TAP_LISTEN="platform_family: small-computer
tap:
  mode: listen
  source: bypass-relay
  ports: [tap0, tap1]
  management: mgmt0
$TAP_RECORD
  ports: [tap0, tap1]"
HOST_VARS="$TAP_INLINE"

# The machine's declaration, changed in the goatnet's repository as a person would.
tap_declare() {
  printf '%s\n' "$2" > "$CLONE/ops/ansible/host_vars/$NODE.yml"
  git -C "$CLONE" -c user.name="vm harness" -c user.email=vm@localhost -c commit.gpgsign=false commit -q -am "vm harness: $1"
  git -C "$CLONE" push -q origin HEAD:main
  echo "declared: $1"
}

# goatrope installs no package: the machine needs tcpdump and ethtool, and the watchdog
# device's module, as goatrope's own deploy guide says.
tap_packages() {
  vm_ssh 'sudo sh -eux' <<'VM'
DEBIAN_FRONTEND=noninteractive apt-get update -q
DEBIAN_FRONTEND=noninteractive apt-get install -yq "linux-modules-extra-$(uname -r)" tcpdump ethtool
modprobe i6300esb
VM
}

# Phase 13, and the play's own output, which goatbuilder keeps in the run's logs.
join_13() {
  local rc=0 f
  "${JOIN[@]}" --from 13 --to 13 || rc=$?
  for f in "$(find "$HOME/.goat/state/runs" -maxdepth 1 -mindepth 1 | sort | tail -1)"/logs/*-13.log; do cat "$f"; done
  return "$rc"
}

# What Ansible said of the task that runs `goatrope deploy` (the play prints no output
# of it): changed, or ok when the machine already matched.
tap_deploy_was() {
  local f
  f="$(find "$HOME/.goat/state/runs" -maxdepth 1 -mindepth 1 | sort | tail -1)"
  cat "$f"/logs/*-13.log | awk 'p && NF {print "goatrope deploy task: " $1; exit} /^TASK \[goatrope-tap : goatrope-tap \| goatrope deploy\]/ {p=1}'
}

# goatrope's own comparison of the machine with its declaration.
# shellcheck disable=SC2016 # it runs on the VM
tap_check() { vm_ssh 'sudo goatrope check; rc=$?; sudo goatrope status; exit $rc'; }

# tap_recorded <feed step> <port...>: how many frames of that step's feed the machine
# recorded on each port, once each recorder has written out what it holds (tcpdump
# writes its buffer on SIGUSR2).
tap_recorded() {
  local run
  run="$(sed -n 's/^run \([0-9a-f]\{16\}\):.*/\1/p' "$RECORD/$1.log")"; shift
  [ -n "$run" ] || { echo "no run id in that step's log"; return 1; }
  vm_ssh "sudo systemctl kill -s USR2 'goatrope-record@*' && sleep 2 && sudo python3 - $run $*" < "$HERE/tap-count.py"
}

# The machine powers off, and the VM stays as a machine that is off.
tap_power_off() {
  vm_ssh 'sudo systemctl poweroff' || true
  local i
  for i in $(seq 1 60); do
    if ! vm_ssh true 2>/dev/null; then sleep 5; kill -0 "$VM_PID" && echo "the machine is off; its links' hubs remain"; return; fi
    sleep 5
  done
  echo "the machine still answers"; return 1
}

# A listening tap sends nothing: no frame leaves either port in 30 seconds.
tap_silent() {
  # shellcheck disable=SC2016 # it runs on the VM
  vm_ssh 'set -e
a=$(cat /sys/class/net/tap0/statistics/tx_packets /sys/class/net/tap1/statistics/tx_packets | tr "\n" " ")
sleep 30
b=$(cat /sys/class/net/tap0/statistics/tx_packets /sys/class/net/tap1/statistics/tx_packets | tr "\n" " ")
echo "frames sent by tap0, tap1: before $a, after $b"
[ "$a" = "$b" ] && echo "no frame sent"'
}

type_cases() {
  tap_declare "no tap declared" "platform_family: small-computer
$TAP_RECORD
  ports: [tap0]" > /dev/null
  step refused-no-mode 2 "GB-380" "declare no tap" "!Phase 1 ·" -- "${JOIN[@]}" --dry-run
  tap_declare "management on a tap port" "platform_family: small-computer
tap:
  mode: inline
  ports: [tap0, tap1]
  management: tap0
$TAP_RECORD
  ports: [tap0]" > /dev/null
  step refused-management-on-a-port 2 "GB-380" "tap0" "!Phase 1 ·" -- "${JOIN[@]}" --dry-run
  step declared-inline 0 "declared: inline" -- tap_declare inline "$TAP_INLINE"
  step packages 0 -- tap_packages
  step phase-13-inline 0 "release verified: $GOATROPE_ARCHIVE" "TASK [goatrope | install the tap]" "failed=0" "!fatal:" -- join_13
  step goatrope-installed 0 "goatrope deploy task: changed:" -- tap_deploy_was
  step goatrope-check-inline 0 "matches the declaration" -- tap_check
  # A known feed across the link, each way, and in the recording on tap0, which sees both.
  step feed-inline-1-to-2 0 "received 500 of them at end 2a" -- "${FAREND[@]}" --from 1a --to 2a
  step feed-inline-2-to-1 0 "received 500 of them at end 1a" -- "${FAREND[@]}" --from 2a --to 1a
  step recorded-inline-1-to-2 0 "port tap0: 500 frames" -- tap_recorded feed-inline-1-to-2 tap0
  step recorded-inline-2-to-1 0 "port tap0: 500 frames" -- tap_recorded feed-inline-2-to-1 tap0
  # A cloud image's root is not encrypted: that row fails on a machine that is otherwise a tap.
  step doctor-live-inline 1 "one bridge of exactly tap0, tap1, STP off, forward delay zero, LLDP forwarded" \
    "no address on tap0, tap1" "the default route is on mgmt0" "a recorder is on the port, not on a bridge" \
    "boot waits for none of tap0, tap1" "a hardware watchdog restarts a hung machine" "the root is not encrypted" \
    "!FAIL  tap $NODE inline" "!FAIL  tap $NODE addresses" "!FAIL  tap $NODE recording" "!FAIL  tap $NODE silent" "!FAIL  tap $NODE watchdog" -- "${DOCTOR[@]}" --live
  step phase-13-inline-again 0 "failed=0" "!fatal:" -- join_13
  step goatrope-left-alone 0 "goatrope deploy task: ok:" -- tap_deploy_was
  step declared-listen 0 "declared: listen" -- tap_declare listen "$TAP_LISTEN"
  step phase-13-listen 0 "failed=0" "!fatal:" -- join_13
  step goatrope-reinstalled 0 "goatrope deploy task: changed:" -- tap_deploy_was
  step goatrope-check-listen 0 "matches the declaration" -- tap_check
  step doctor-live-listen 1 "tap0, tap1 in no bridge, and every frame they would send is dropped" \
    "no address on tap0, tap1" "a recorder is on the port, not on a bridge" "the root is not encrypted" \
    "!FAIL  tap $NODE listen" "!FAIL  tap $NODE addresses" "!FAIL  tap $NODE recording" "!FAIL  tap $NODE silent" -- "${DOCTOR[@]}" --live
  step listen-sends-nothing 0 "no frame sent" -- tap_silent
  # Each port's feed reaches its far end, is recorded on that port only, and nothing of
  # it reaches the other port.
  step feed-listen-1 0 "received 500 of them at end 1b" -- "${FAREND[@]}" --from 1a --to 1b
  step feed-listen-2 0 "received 500 of them at end 2b" -- "${FAREND[@]}" --from 2a --to 2b
  step feed-listen-not-across 0 "received 0 of them at end 2a" -- "${FAREND[@]}" --from 1a --to 2a --expect 0
  step recorded-listen-1 0 "port tap0: 500 frames" "port tap1: 0 frames" -- tap_recorded feed-listen-1 tap0 tap1
  step recorded-listen-2 0 "port tap1: 500 frames" "port tap0: 0 frames" -- tap_recorded feed-listen-2 tap0 tap1
  # The machine stops: the far end loses none.
  step listen-machine-off 0 "the machine is off" -- tap_power_off
  step feed-listen-machine-off 0 "received 500 of them at end 1b" -- "${FAREND[@]}" --from 1a --to 1b
}
