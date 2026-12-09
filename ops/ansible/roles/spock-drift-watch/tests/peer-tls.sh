#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# spock-peer-tls-watch.sh and spock-drift-watch.sh's TLS DSN, with no Postgres:
#   - a stand-in server answers a Postgres SSLRequest with 'S' and then TLS,
#     holding a certificate for pg.zagros-b.example.org from a test CA
#   - the TLS check reports 1 for that peer against that CA's bundle file, and 0
#     for a wrong tls_name, a bundle of another CA, or a missing bundle file
#   - days left are reported for each CA in a file, and the newest per file
#   - drift-watch's DSN for a peer with tls_name and bundle_site is verify-full
#     with that bundle, channel binding and SCRAM, and a peer naming only one
#     of the two is not connected to
# Needs openssl, jq and python3.
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
TW="$HERE/../files/spock-peer-tls-watch.sh"
DW="$HERE/../files/spock-drift-watch.sh"
W="$(mktemp -d)"
SRV=""
trap '[ -n "$SRV" ] && kill "$SRV" 2>/dev/null; [ -n "${KEEP:-}" ] || rm -rf "$W"' EXIT
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }

mkca() {  # mkca <name> <days>
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$W/$1.key" -out "$W/$1.pem" \
    -days "$2" -subj "/CN=$1" -addext basicConstraints=critical,CA:true -addext keyUsage=critical,keyCertSign >/dev/null 2>&1
}
mkca ca-b 30
mkca ca-b-next 400
mkca ca-other 30
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$W/srv.key" -out "$W/srv.csr" \
  -subj "/CN=pg.zagros-b.example.org" >/dev/null 2>&1
printf 'subjectAltName=DNS:pg.zagros-b.example.org\n' > "$W/ext"
openssl x509 -req -in "$W/srv.csr" -CA "$W/ca-b.pem" -CAkey "$W/ca-b.key" -CAcreateserial -days 10 \
  -extfile "$W/ext" -out "$W/srv.pem" >/dev/null 2>&1

cat > "$W/srv.py" <<'PY'
import socket, ssl, sys
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(sys.argv[1], sys.argv[2])
s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen(8)
open(sys.argv[3], "w").write(str(s.getsockname()[1]))
while True:
    c, _ = s.accept()
    try:
        c.recv(8)
        c.sendall(b"S")
        t = ctx.wrap_socket(c, server_side=True)
        t.close()
    except Exception:
        c.close()
PY
python3 -I "$W/srv.py" "$W/srv.pem" "$W/srv.key" "$W/port" &
SRV=$!
for _ in $(seq 1 50); do [ -s "$W/port" ] && break; sleep 0.1; done
PORT=$(cat "$W/port")

mkdir -p "$W/bundles"
cp "$W/ca-b.pem" "$W/bundles/zagros-b.pem"
cat "$W/ca-other.pem" "$W/ca-b-next.pem" > "$W/bundles/zagros-c.pem"
peer() {  # peer <name> <tls_name> <bundle_site>
  printf '{"name":"%s","host":"127.0.0.1","port":%s,"dbname":"netbird","user":"replicator","passfile":"%s","tls_name":"%s","bundle_site":"%s"}' \
    "$1" "$PORT" "$W/pgpass" "$2" "$3"
}
PEERS="[$(peer good pg.zagros-b.example.org zagros-b),$(peer wrong-name pg.zagros-x.example.org zagros-b),$(peer other-ca pg.zagros-b.example.org zagros-c),$(peer no-file pg.zagros-b.example.org zagros-d)]"
printf '%s\n' "SPOCK_DRIFT_SITE=zagros-a" "SPOCK_DRIFT_PEERS='$PEERS'" "SPOCK_DRIFT_BUNDLE_DIR=$W/bundles" \
  "SPOCK_TLS_TEXTFILE=$W/tls.prom" "SPOCK_DRIFT_TEXTFILE=$W/drift.prom" "SPOCK_DRIFT_TABLES='[{\"db\":\"netbird\",\"table\":\"peers\"}]'" > "$W/env"

if SPOCK_DRIFT_ENV_FILE="$W/env" bash "$TW" 2>"$W/tls.err"; then ok "TLS check exits 0 with failing peers"; else bad "TLS check exit status"; fi
want() {  # want <peer> <0|1>
  if grep -q "^spock_peer_tls_verified{site=\"zagros-a\",peer=\"$1\",bundle_site=\"[a-z-]*\"} $2\$" "$W/tls.prom"; then
    ok "peer $1 verified=$2"
  else bad "peer $1: want verified=$2"; grep "peer=\"$1\"" "$W/tls.prom"; fi
}
want good 1
want wrong-name 0
want other-ca 0
want no-file 0
b_days=$(sed -n 's/^spock_peer_bundle_newest_ca_days_left{site="zagros-a",bundle_site="zagros-b"} //p' "$W/tls.prom")
c_days=$(sed -n 's/^spock_peer_bundle_newest_ca_days_left{site="zagros-a",bundle_site="zagros-c"} //p' "$W/tls.prom")
c_cas=$(grep -c '^spock_peer_bundle_ca_days_left{site="zagros-a",bundle_site="zagros-c",ca="[0-9A-F]\{16\}"} ' "$W/tls.prom")
if [[ "$b_days" =~ ^(29|30)$ && "$c_days" =~ ^(399|400)$ && "$c_cas" == 2 ]]; then
  ok "days left per CA (2 in zagros-c) and newest per file (zagros-b $b_days, zagros-c $c_days)"
else bad "days left: zagros-b '$b_days', zagros-c '$c_days', CAs in zagros-c $c_cas"; grep days_left "$W/tls.prom"; fi
grep -q '^spock_peer_tls_watch_last_run_seconds{site="zagros-a"} [0-9]*$' "$W/tls.prom" && ok "heartbeat" || bad "heartbeat"

# drift-watch DSN: a stand-in psql records its -d argument and fails, so each
# statement is tried and the run ends; only the DSN is looked at.
mkdir -p "$W/bin"
cat > "$W/bin/psql" <<'PSQL'
#!/usr/bin/env bash
while [ $# -gt 0 ]; do [ "$1" = -d ] && { printf '%s\n' "$2" >> "$PSQL_LOG"; shift; }; shift; done
exit 2
PSQL
chmod +x "$W/bin/psql"
: > "$W/pgpass"
half='{"name":"half","host":"127.0.0.1","port":5432,"dbname":"netbird","user":"replicator","passfile":"'"$W/pgpass"'","tls_name":"pg.zagros-b.example.org"}'
printf '%s\n' "SPOCK_DRIFT_SITE=zagros-a" "SPOCK_DRIFT_TEXTFILE=$W/drift.prom" "SPOCK_DRIFT_BUNDLE_DIR=$W/bundles" \
  "SPOCK_DRIFT_PEERS='[$(peer good pg.zagros-b.example.org zagros-b),$half]'" \
  "SPOCK_DRIFT_TABLES='[{\"db\":\"netbird\",\"table\":\"peers\"}]'" > "$W/env2"
PSQL_LOG="$W/psql.log" PATH="$W/bin:$PATH" SPOCK_DRIFT_ENV_FILE="$W/env2" bash "$DW" >/dev/null 2>"$W/dw.err"
want_dsn="host='pg.zagros-b.example.org' hostaddr='127.0.0.1' sslmode=verify-full sslrootcert='$W/bundles/zagros-b.pem' channel_binding=require port='$PORT' user='replicator' dbname='netbird' require_auth=scram-sha-256 passfile='$W/pgpass'"
if sed "s/ *$//" "$W/psql.log" | grep -qxF "$want_dsn"; then ok "drift-watch DSN is verify-full with the site bundle, channel binding, SCRAM"
else bad "drift-watch DSN"; grep -v nonexistent "$W/psql.log" | sort -u | head -3; fi
if ! grep -q "port='5432'" "$W/psql.log" && grep -q 'peer half needs both tls_name and bundle_site' "$W/dw.err"; then
  ok "a peer with tls_name and no bundle_site is not connected to"
else bad "half-configured peer was connected to or not reported"; fi

[[ "$fails" == 0 ]] && echo "[drift-watch peer-tls] PASS" || { echo "[drift-watch peer-tls] FAIL ($fails)"; exit 1; }
