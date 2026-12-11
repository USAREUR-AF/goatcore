#!/usr/bin/env bash
# Live proof that a write-only identity's DECLARED publisher is delivered:
# runs a real zenohd with the access_control config.json5.j2 generates and a
# publisher holding only a write grant (the assay probe, CN
# goat-assay-probe-trial-peer, which writes volatile/goat-assay/** and reads
# nothing). It declares a publisher and puts COUNT samples; a reader subscribed
# to volatile/goat-assay/** must receive every one. A client drops a declared publisher's puts
# once its subscriber interest finalizes with no subscriber, so without
# `declare_subscriber` egress on the writer's own keys only the first put
# arrives (goatcore#3413).
#
# RUNTIME_VENDOR=1 proves the same for a vendor the portal adds at runtime in
# per-vendor mode with the partner read partition on (where the universal read
# is a named list, so such a vendor holds only its write grant): the template
# renders with no seeded vendor, the portal's own
# code (ops/goat-zenoh-portal/internal/acl, through TestAddVendorToConfigFile)
# adds vendor `acme`, and acme-trial-peer is the write-only publisher on acme/**.
#
# Requires docker (and go, for RUNTIME_VENDOR=1). Tears everything down on exit.
#   ops/ansible/roles/goat-zenoh/tests/writer-interest-proof.sh [template]
#   RUNTIME_VENDOR=1 ops/ansible/roles/goat-zenoh/tests/writer-interest-proof.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROLE="$(cd "$HERE/.." && pwd)"
WORK="$(mktemp -d -t writer-interest.XXXXXX)"
TPL="${1:-$ROLE/templates/config.json5.j2}"
REPO="$(cd "$ROLE/../../../.." && pwd)"
RUNTIME_VENDOR="${RUNTIME_VENDOR:-0}"
if [ "$RUNTIME_VENDOR" = 1 ]; then
  MODEL="per-vendor"; PUB_CN="acme-trial-peer"; KEY="acme/writer-interest"; SUB_KEY="acme/**"
else
  MODEL="per-uuid-slot-pool"; PUB_CN="goat-assay-probe-trial-peer"
  KEY="volatile/goat-assay/writer-interest"; SUB_KEY="volatile/goat-assay/**"
fi
COUNT=20
CERTS="$WORK/certs"; mkdir -p "$CERTS"
NET="writer-interest-net"
IMG="${ZENOH_ROUTER_IMAGE:-eclipse/zenoh:1.10.2@sha256:1885c59e7df9f38f73cc3ec0ba5b8efccb566b059a9ae3dd9c3095dcf760b86f}"   # candidate suite overrides (ADR 1262)
ZENOH_CLIENT_VERSION="${ZENOH_CLIENT_VERSION:-1.10.2}"
CLIENT_IMG="slotpool-iso-client:${ZENOH_CLIENT_VERSION}"
SALT="isoproof"
FAILS=0

cleanup() {
  docker rm -f wi-router wi-sub wi-pub >/dev/null 2>&1
  docker network rm "$NET" >/dev/null 2>&1
  rm -rf "$WORK"
}
trap cleanup EXIT
ok(){ echo "  PASS: $1"; }
bad(){ echo "  FAIL: $1"; FAILS=$((FAILS+1)); }

anchor(){ python3 -c "import hashlib,sys;print(hashlib.sha256(f'$SALT:{sys.argv[1]}'.encode()).hexdigest()[:32])" "$1"; }
A0="$(anchor 0)"; A1="$(anchor 1)"
echo "slot anchors: 0=$A0  1=$A1"

# --- 1. render the template; in RUNTIME_VENDOR mode the portal adds a vendor ---
python3 - "$TPL" "$MODEL" "$HERE/slot-fragment" > "$WORK/full.json5" <<'PY'
import hashlib, sys
from jinja2 import Environment, BaseLoader
tpl, model = sys.argv[1], sys.argv[2]
sys.path.insert(0, sys.argv[3])
import slotfragment  # GHSA-rr3p: slot subjects come from the portal's fragment
_a = lambda k: hashlib.sha256(f"isoproof:{k}".encode()).hexdigest()[:32]
# slots 0 and 1 assigned at generation 0 (CN = bare anchor, the certs below)
frag = slotfragment.render([(_a(0), _a(0)), (_a(1), _a(1)), (_a(2), ""), (_a(3), "")])
e = Environment(loader=BaseLoader(), trim_blocks=True, lstrip_blocks=True)
e.filters["hash"] = lambda s, algo="sha256": hashlib.new(algo, str(s).encode()).hexdigest()
e.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).strip().lower() in ("true", "yes", "1", "on")
rendered = e.from_string(open(tpl).read()).render(
    goat_zenoh_listen_host="0.0.0.0", goat_zenoh_listen_port=7447,
    goat_zenoh_rest_port=8000, goat_zenoh_retention_days=7, goat_zenoh_audit_retention_days=365,
    goat_zenoh_tx_queue_size=None, goat_zenoh_tx_block_wait_before_close_us=2000000,
    goat_zenoh_storage_path="/data", goat_zenoh_tls_dir="/certs",
    zenoh_seed_vendors=[], zenoh_identity_model=model,
    zenoh_slot_pool_size=4, zenoh_slot_pool_salt="isoproof",
    zenoh_universal_read_cns=["reader-trial-peer"], zenoh_slot_fragment_content=frag,
    # per-vendor with the partner read partition on: the universal read is the
    # named list, so a runtime vendor holds only its write grant
    **({"zenoh_partner_read_partition": True, "zenoh_partner_read_lanes": {"0" * 32: ["REL-ALL"]}}
       if model == "per-vendor" else {}))
print(rendered)
PY
if [ "$RUNTIME_VENDOR" = 1 ]; then
  ( cd "$REPO/ops/goat-zenoh-portal" && ACL_ADD_VENDOR_CONFIG="$WORK/full.json5" ACL_ADD_VENDOR_NAME=acme \
      go test -count=1 -run '^TestAddVendorToConfigFile$' ./internal/acl >/dev/null ) \
    && ok "the portal added vendor acme to the rendered config" || bad "the portal could not add vendor acme"
fi
# --- minimal zenohd config: the access_control block, no storage or REST ---
python3 - "$WORK/full.json5" > "$WORK/router.json5" <<'PY'
import sys
rendered = open(sys.argv[1]).read()
# brace-extract the access_control: { ... } block
i = rendered.index("access_control: {")
j = rendered.index("{", i); depth = 0
for k in range(j, len(rendered)):
    if rendered[k] == "{": depth += 1
    elif rendered[k] == "}":
        depth -= 1
        if depth == 0: end = k + 1; break
acl = rendered[i:end]
print("{\n  mode: \"router\",\n  listen: { endpoints: [\"tls/0.0.0.0:7447\"] },")
print("""  transport: { link: { tls: {
    listen_certificate: "/certs/router-cert.pem",
    listen_private_key: "/certs/router-key.pem",
    root_ca_certificate: "/certs/ca-root-cert.pem",
    enable_mtls: true,
  } } },""")
print("  " + acl + ",\n}")
PY
grep -q "$([ "$RUNTIME_VENDOR" = 1 ] && echo trial-peer-w-acme || echo infra-w-assay-probe)" "$WORK/router.json5" \
  && ok "config carries the publisher's write rule" || bad "config has no write rule for the publisher"

# --- 2. certs: CA, router, the write-only assay probe, a reader ---
cd "$CERTS" || exit 1
openssl ecparam -name prime256v1 -genkey -noout -out ca-key.pem 2>/dev/null
openssl req -x509 -new -key ca-key.pem -days 1 -subj "/CN=wi-ca" -out ca-root-cert.pem 2>/dev/null
mkcert(){ # $1=name(file stem) $2=CN $3=SAN
  openssl ecparam -name prime256v1 -genkey -noout -out "$1-key.pem" 2>/dev/null
  openssl req -new -key "$1-key.pem" -subj "/CN=$2" -out "$1.csr" 2>/dev/null
  openssl x509 -req -in "$1.csr" -CA ca-root-cert.pem -CAkey ca-key.pem -CAcreateserial \
    -days 1 -out "$1-cert.pem" -extfile <(printf "subjectAltName=%s" "$3") 2>/dev/null
}
mkcert router wi-router                   "DNS:wi-router,DNS:localhost,IP:127.0.0.1"
mkcert probe  "$PUB_CN"                  "DNS:probe"
mkcert reader reader-trial-peer           "DNS:reader"
chmod 644 ./*.pem

# --- 3. client image (python + zenoh) ---
printf 'FROM python:3.12-slim\nRUN pip install --no-cache-dir eclipse-zenoh==%s\n' "$ZENOH_CLIENT_VERSION" > "$WORK/Dockerfile.client"
docker build -q -t "$CLIENT_IMG" -f "$WORK/Dockerfile.client" "$WORK" >/dev/null 2>&1 && ok "built zenoh client image" || bad "client image build failed"

# --- 4. router ---
docker network create "$NET" >/dev/null 2>&1
docker run -d --name wi-router --network "$NET" \
  -v "$CERTS:/certs:ro" -v "$WORK/router.json5:/router.json5:ro" \
  "$IMG" -c /router.json5 >/dev/null 2>&1
sleep 4
docker ps --filter name=wi-router --filter status=running -q | grep -q . && ok "zenohd running" || { bad "zenohd not running"; docker logs wi-router 2>&1 | tail -15; }

# --- 5. reader on the writer's keys, then the declared publisher ---
docker run -d --name wi-sub --network "$NET" -v "$CERTS:/certs:ro" -v "$HERE/iso_client.py:/c.py:ro" \
  "$CLIENT_IMG" python /c.py sub /certs/reader-cert.pem /certs/reader-key.pem /certs/ca-root-cert.pem tls/wi-router:7447 12 "$SUB_KEY" >/dev/null 2>&1
sleep 3
docker run --rm --name wi-pub --network "$NET" -v "$CERTS:/certs:ro" -v "$HERE/iso_client.py:/c.py:ro" \
  "$CLIENT_IMG" python /c.py declpub /certs/probe-cert.pem /certs/probe-key.pem /certs/ca-root-cert.pem tls/wi-router:7447 \
  "$KEY" "$COUNT" >/dev/null 2>&1
sleep 2
GOT="$(docker logs wi-sub 2>&1 | grep -c "RECV $KEY")"
echo "  received $GOT of $COUNT"
[ "$GOT" -eq "$COUNT" ] && ok "every put of the write-only identity's declared publisher reached the reader" \
                         || bad "the declared publisher's puts were dropped after the interest finalized ($GOT of $COUNT)"

echo
[ $FAILS -eq 0 ] && echo "WRITER INTEREST PROOF PASSED" || echo "$FAILS CHECK(S) FAILED"
exit $FAILS
