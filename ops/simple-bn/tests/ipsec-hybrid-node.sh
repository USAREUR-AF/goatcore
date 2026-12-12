#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# One IKEv2 gateway inside an Ubuntu container, for ipsec-hybrid-peers.sh.
#
#   ipsec-hybrid-node.sh install
#   ipsec-hybrid-node.sh start <our id> <peer id> <peer address or %any> initiator|responder <ike> <esp>
#   ipsec-hybrid-node.sh load <rendered swanctl file>
#
# start writes a PSK connection with the given proposals, starts charon and loads it; an
# initiator dials the peer. The PSK is a fixed test value: these gateways carry nothing.
set -uo pipefail

case "${1:-}" in
  install)
    export DEBIAN_FRONTEND=noninteractive
    apt-get -o Acquire::Retries=3 update -qq >/dev/null &&
      apt-get -o Acquire::Retries=3 install -y -qq charon-systemd strongswan-swanctl >/dev/null || exit 1
    dpkg-query -W -f='${Package} ${Version}\n' libstrongswan
    ;;
  start)
    id=$2 peer_id=$3 peer=$4 role=$5 ike=$6 esp=$7
    action=none; [ "$role" = initiator ] && action=start
    cat > /etc/swanctl/conf.d/hybrid-test.conf <<EOF
connections {
  hybrid-test {
    version = 2
    local_addrs = %any
    remote_addrs = $peer
    proposals = $ike
    local {
      auth = psk
      id = $id
    }
    remote {
      auth = psk
      id = $peer_id
    }
    children {
      hybrid-test {
        esp_proposals = $esp
        start_action = $action
      }
    }
  }
}
secrets {
  ike-hybrid-test {
    id-a = $id
    id-b = $peer_id
    secret = 0sZ29hdGNvcmUtaHlicmlkLXRlc3QtcHNrLTAxMjM0
  }
}
EOF
    if [ ! -S /var/run/charon.vici ]; then
      # its own session, so it outlives this `docker exec`
      setsid -f charon-systemd </dev/null >/var/log/charon.log 2>&1
      for _ in $(seq 1 40); do [ -S /var/run/charon.vici ] && break; sleep 0.5; done
    fi
    swanctl --load-all --noprompt 2>&1 | grep -v "^plugin '"
    ;;
  load)
    rm -f /etc/swanctl/conf.d/*.conf
    install -m 0600 "$2" /etc/swanctl/conf.d/simple-bn.conf
    swanctl --load-all --noprompt 2>&1 | grep -v "^plugin '"
    ;;
  *)
    echo "usage: $0 install | start <id> <peer id> <peer> initiator|responder <ike> <esp> | load <file>" >&2
    exit 2
    ;;
esac
