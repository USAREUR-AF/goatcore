#!/usr/bin/env bash
# ops/ci/test-rpi-tang-linux.sh — run ops/rpi-base-image/04-bind-tang.sh --device-only
# against a real LUKS2 device (a loop device over a scratch file) and a real Tang
# server (tangd on this machine, on a free local port), and read what it did.
#
#   1. Refusals, before the device changes: a URL that is not one, a thumbprint
#      that is not one, and a thumbprint of another key (Clevis does not trust
#      the server's advertisement, so nothing is bound).
#   2. A binding: the keyslot Clevis adds is converted to PBKDF2, the binding
#      opens the device through the server, and `clevis luks unlock` maps it.
#      A second run binds nothing more.
#   3. With the server stopped, the binding opens nothing: the unlock depends
#      on the network that reaches the server.
#
# Needs root through sudo, cryptsetup, clevis with its LUKS pin, jose, tang
# (tangd and tangd-keygen), socat and python3. Linux only.
#
# Exit: 0 pass, 1 a check failed, 2 could not run.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
STEP_SCRIPT="$REPO_ROOT/ops/rpi-base-image/04-bind-tang.sh"

[ "$(uname -s)" = Linux ] || { echo "SKIP-NOT-POSSIBLE: Linux only" >&2; exit 2; }
SUDO=""
[ "$(id -u)" -eq 0 ] || SUDO=sudo
for t in cryptsetup clevis jose socat losetup python3; do
    command -v "$t" >/dev/null 2>&1 || { echo "FAIL: missing $t" >&2; exit 2; }
done
TANGD=""
for p in /usr/libexec/tangd /usr/lib/x86_64-linux-gnu/tangd /usr/lib/tang/tangd; do [ -x "$p" ] && TANGD="$p" && break; done
KEYGEN=""
for p in /usr/libexec/tangd-keygen /usr/lib/x86_64-linux-gnu/tangd-keygen /usr/lib/tang/tangd-keygen; do [ -x "$p" ] && KEYGEN="$p" && break; done
[ -n "$TANGD" ] && [ -n "$KEYGEN" ] || { echo "FAIL: tangd or tangd-keygen not found" >&2; exit 2; }

WORK="$(mktemp -d)"
LOOP=""
SERVER=""
cleanup() {
    [ -n "$SERVER" ] && { kill "$SERVER" 2>/dev/null || true; }
    $SUDO cryptsetup close tangtest 2>/dev/null || true
    [ -n "$LOOP" ] && { $SUDO losetup -d "$LOOP" 2>/dev/null || true; }
    $SUDO rm -rf "$WORK"
}
trap cleanup EXIT

FAILS=0
pass() { echo "PASS: $*"; }
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }

# The server's keys, and its signing key's thumbprint, read here, beside it.
mkdir -p "$WORK/db" "$WORK/other"
"$KEYGEN" "$WORK/db" >/dev/null
"$KEYGEN" "$WORK/other" >/dev/null
thp_of() {
    local k
    for k in "$1"/*.jwk; do
        if grep -q '"sign"' "$k"; then
            jose jwk thp -i "$k"; return 0
        fi
    done
    return 1
}
THP="$(thp_of "$WORK/db")"
OTHER_THP="$(thp_of "$WORK/other")"
[ -n "$THP" ] && [ -n "$OTHER_THP" ] && [ "$THP" != "$OTHER_THP" ] || { echo "FAIL: could not read the keys' thumbprints" >&2; exit 2; }

PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
URL="http://127.0.0.1:$PORT"
start_server() {
    socat "TCP-LISTEN:$PORT,bind=127.0.0.1,reuseaddr,fork" "EXEC:$TANGD $WORK/db" 2>/dev/null &
    SERVER=$!
    local _i
    for _i in $(seq 1 50); do curl -fsS "$URL/adv" >/dev/null 2>&1 && return 0; sleep 0.1; done
    echo "FAIL: tangd did not answer at $URL" >&2; exit 2
}
start_server

# A LUKS2 device with its passphrase in keyslot 0, as encrypt-rootfs.sh leaves the root.
printf 'the recovery passphrase\n' > "$WORK/pass"
truncate -s 64M "$WORK/disk.img"
LOOP="$($SUDO losetup --find --show "$WORK/disk.img")"
$SUDO cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 --pbkdf-force-iterations 1000 --key-file "$WORK/pass" "$LOOP"
run_step() { $SUDO env ROOT_PART="$LOOP" LUKS_KEY_FILE="$WORK/pass" "$@" bash "$STEP_SCRIPT" --device-only; }
slots() { $SUDO cryptsetup luksDump --dump-json-metadata "$LOOP" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["keyslots"]))'; }

# 1. Refusals.
rc=0; run_step TANG_URL=ftp://127.0.0.1 TANG_THP="$THP" > "$WORK/out" 2>&1 || rc=$?
if [ "$rc" = 2 ] && grep -q "TANG_URL is the Tang server's URL" "$WORK/out"; then pass "a URL that is not http(s) is refused"; else fail "a URL that is not http(s): exit $rc"; fi
rc=0; run_step TANG_URL="$URL" TANG_THP=short > "$WORK/out" 2>&1 || rc=$?
if [ "$rc" = 2 ] && grep -q "never trusts a key on first sight" "$WORK/out"; then pass "a thumbprint that is not one is refused"; else fail "a bad thumbprint: exit $rc"; fi
rc=0; run_step TANG_URL="$URL" TANG_THP="$OTHER_THP" > "$WORK/out" 2>&1 || rc=$?
if [ "$rc" != 0 ] && [ "$(slots)" = 1 ]; then pass "another key's thumbprint binds nothing"; else fail "another key's thumbprint: exit $rc, $(slots) keyslots"; fi

# 2. A binding.
rc=0; run_step TANG_URL="$URL" TANG_THP="$THP" > "$WORK/out" 2>&1 || rc=$?
if [ "$rc" = 0 ] && [ "$(slots)" = 2 ] && grep -q "the Tang binding opens" "$WORK/out"; then pass "bound in a second keyslot, and the binding opens the device"; else fail "binding: exit $rc, $(slots) keyslots"; sed 's/^/    /' "$WORK/out"; fi
kdfs="$($SUDO cryptsetup luksDump --dump-json-metadata "$LOOP" | python3 -c 'import json,sys; print(" ".join(sorted({k["kdf"]["type"] for k in json.load(sys.stdin)["keyslots"].values()})))')"
if [ "$kdfs" = pbkdf2 ]; then pass "every keyslot is pbkdf2"; else fail "keyslot KDFs: $kdfs"; fi
if $SUDO clevis luks unlock -d "$LOOP" -n tangtest && [ -b /dev/mapper/tangtest ]; then pass "clevis luks unlock maps the device through the server"; else fail "clevis luks unlock"; fi
$SUDO cryptsetup close tangtest 2>/dev/null || true
rc=0; run_step TANG_URL="$URL" TANG_THP="$THP" > "$WORK/out" 2>&1 || rc=$?
if [ "$rc" = 0 ] && [ "$(slots)" = 2 ] && grep -q "already bound to $URL" "$WORK/out"; then pass "a second run binds nothing more"; else fail "second run: exit $rc, $(slots) keyslots"; fi

# 3. With the server stopped, the binding opens nothing.
kill "$SERVER" 2>/dev/null || true; wait "$SERVER" 2>/dev/null || true; SERVER=""
if $SUDO clevis luks unlock -d "$LOOP" -n tangtest 2>/dev/null; then fail "the device opened with the server stopped"; $SUDO cryptsetup close tangtest || true; else pass "with the server stopped, the binding opens nothing"; fi
if $SUDO cryptsetup --test-passphrase open --type luks2 "$LOOP" --key-file "$WORK/pass"; then pass "the recovery passphrase still opens it"; else fail "the recovery passphrase no longer opens it"; fi

echo "test-rpi-tang-linux: $FAILS failed"
[ "$FAILS" = 0 ]
