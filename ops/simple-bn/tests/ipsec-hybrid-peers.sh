#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Encryption stage 2's hybrid key exchange between real strongSwan gateways, in Ubuntu containers
# (docs/design/simple-boundary-node.md §4). Needs Docker; CI runs it (boundary-and-door.yml, job
# ipsec-hybrid). The proposals are the ones the role renders (render_ipsec_sample.py --proposals).
#
#   1. 26.04 to 26.04, both requiring the hybrid: the IKE SA carries KE1_ML_KEM_768.
#   2. 26.04 preferring the hybrid, to a 24.04 gateway with classical proposals: the IKE SA is
#      ECP_384 with no additional key exchange.
#   3. 24.04 refuses to load a hybrid proposal (strongSwan 5.9 has no RFC 9370).
#   4. The 26.04 charon registers ML_KEM_768 and ML_KEM_1024 from its openssl plugin and loads
#      the role's rendered hybrid connections, mlkem768 and mlkem1024.
#
#   bash ops/simple-bn/tests/ipsec-hybrid-peers.sh
set -uo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
# The digests goatbuilder's Ubuntu bundles pin (ops/goatbuilder/bundle-ubuntu.yaml).
U2404=ubuntu:24.04@sha256:fe81560990fae86dc4743202b2cb4d3df98d0bcf949173cecef15ce1127ef852
U2604=ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd
NET=sbn-hybrid-$$
NODES="r26 i26 p26 r24 l24"
work=$(mktemp -d)
fails=0

cleanup() {
    for n in $NODES; do docker rm -f "$NET-$n" >/dev/null 2>&1; done
    docker network rm "$NET" >/dev/null 2>&1
    rm -rf "$work"
}
trap cleanup EXIT

ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }

proposals() { python3 "$HERE/render_ipsec_sample.py" --proposals "$1"; }
read -r -d '' H_IKE H_ESP < <(proposals hybrid; printf '\0') || true
read -r -d '' P_IKE P_ESP < <(proposals preferred; printf '\0') || true
read -r -d '' C_IKE C_ESP < <(proposals classical; printf '\0') || true
for v in H_IKE H_ESP P_IKE P_ESP C_IKE C_ESP; do
    [ -n "${!v}" ] || { echo "render_ipsec_sample.py gave no proposals"; exit 1; }
done
echo "required:  $H_IKE | $H_ESP"
echo "preferred: $P_IKE | $P_ESP"
echo "classical: $C_IKE | $C_ESP"
python3 "$HERE/render_ipsec_sample.py" hybrid "$work/hybrid-768.conf" || exit 1
python3 "$HERE/render_ipsec_sample.py" hybrid-1024 "$work/hybrid-1024.conf" || exit 1
cp "$HERE/ipsec-hybrid-node.sh" "$work/node.sh"
chmod -R a+rX "$work"

docker network create "$NET" >/dev/null || exit 1
image() { case $1 in *24) echo "$U2404" ;; *) echo "$U2604" ;; esac; }
for n in $NODES; do
    docker run -d --name "$NET-$n" --hostname "$n" --network "$NET" --cap-add NET_ADMIN \
        -v "$work:/t:ro" "$(image "$n")" sleep infinity >/dev/null || exit 1
done
pids=""
for n in $NODES; do
    docker exec "$NET-$n" bash /t/node.sh install >"$work/install-$n.log" 2>&1 &
    pids="$pids $!"
done
for p in $pids; do wait "$p" || { cat "$work"/install-*.log; exit 1; }; done
cat "$work"/install-*.log

node() { local n=$1; shift; docker exec "$NET-$n" bash /t/node.sh "$@"; }
sas() { docker exec "$NET-$1" swanctl --list-sas --ike hybrid-test 2>/dev/null | grep -v "^plugin '"; }
established() { # node -> the IKE SA's algorithm line once it is established (30 s at most)
    for _ in $(seq 1 30); do
        out=$(sas "$1")
        if echo "$out" | grep -q ESTABLISHED && echo "$out" | grep -q INSTALLED; then
            echo "$out" | grep -E '^ +[A-Z0-9_]+-?[0-9]*/' | head -1
            return 0
        fi
        sleep 1
    done
    echo "$out"
    return 1
}

# 1. both require the hybrid
node r26 start r26 i26 %any responder "$H_IKE" "$H_ESP" >/dev/null
node i26 start i26 r26 "$NET-r26" initiator "$H_IKE" "$H_ESP" >/dev/null
algs=$(established i26)
echo "  i26 -> r26: $algs"
if echo "$algs" | grep -q '/ECP_384/KE1_ML_KEM_768$'; then ok "26.04 to 26.04, hybrid required: ECP_384 then ML_KEM_768"; else bad "26.04 to 26.04, hybrid required"; fi

# 2. hybrid preferred, to a classical 24.04 gateway
node r24 start r24 p26 %any responder "$C_IKE" "$C_ESP" >/dev/null
node p26 start p26 r24 "$NET-r24" initiator "$P_IKE" "$P_ESP" >/dev/null
algs=$(established p26)
echo "  p26 -> r24: $algs"
if echo "$algs" | grep -q '/ECP_384$'; then ok "26.04 preferring the hybrid falls back to classical with a 24.04 gateway"; else bad "hybrid preferred to a 24.04 gateway"; fi

# 3. 24.04 cannot load a hybrid proposal
out=$(node l24 start l24 nobody %any responder "$H_IKE" "$C_ESP" 2>&1)
if echo "$out" | grep -q "invalid value for: proposals"; then ok "24.04 refuses a hybrid proposal"; else echo "$out"; bad "24.04 refuses a hybrid proposal"; fi

# 4. the 26.04 charon's ML-KEM methods, and the role's rendered hybrid connections
algs=$(docker exec "$NET-r26" swanctl --list-algs 2>/dev/null)
for k in ML_KEM_768 ML_KEM_1024; do
    if echo "$algs" | grep -q "^  $k\[openssl\]$"; then ok "26.04 charon registers $k from openssl"; else bad "26.04 charon registers $k"; fi
done
for f in hybrid-768 hybrid-1024; do
    out=$(node r26 load "/t/$f.conf" 2>&1)
    if echo "$out" | grep -q "loaded connection 'simple-bn-lab'" && ! echo "$out" | grep -qiE "fail|invalid"; then
        ok "26.04 loads the role's $f connection"
    else
        echo "$out" | grep -v secret
        bad "26.04 loads the role's $f connection"
    fi
done

if [ "$fails" -ne 0 ]; then
    for n in i26 p26; do echo "--- $n charon log"; docker exec "$NET-$n" tail -40 /var/log/charon.log; done
    exit 1
fi
