#!/usr/bin/env bash
# tls-probe.sh: the probe of ADR 1302 decision 10 for the database hop (validated encryption
# on every hop, row 5), against a running postgres-spock container.
#
#   tls-probe.sh --container NAME --host HOST --port PORT --ca CA.crt \
#                --cert CLIENT.crt --key CLIENT.key --user ROLE [--dbname DB]
#
# The client certificate's subject CN is ROLE; the role's password, if it has one, is in
# PGPASSWORD, and it is also the password of the role postgres (the check that refuses the
# certificate for postgres needs the password to pass first). The client tools (psql,
# openssl s_client) run in a container of the server's image on the host network, as the
# calling user, so nothing is installed on the host.
#
# Part 1, the module: the postmaster maps the OpenSSL FIPS Provider 3.1.2 and no other
#   fips.so, runs with the postgres-only OpenSSL configuration, and that configuration loads
#   the fips and base providers and not the default provider.
# Part 2, an approved handshake: TLS 1.3, TLS_AES_256_GCM_SHA384, ECDHE on P-256, with the
#   client certificate, sslmode=verify-full against CA; pg_stat_ssl shows ssl, the suite and
#   the client's DN.
# Part 3, refusals: sslmode=disable, a connection with no client certificate, the client
#   certificate presented for another role (postgres), a ChaCha20-Poly1305-only client, an X25519-only
#   client and a TLS 1.2 client are each refused; and every TCP connection in pg_stat_ssl has
#   ssl and a client DN.
#
# Prints one line per check, PASS or FAIL; exits 1 if any check failed, 2 on a usage error.
set -uo pipefail

usage() { sed -n '5,6p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }
container="" host="" port="" ca="" cert="" key="" user="" db=postgres
while [ $# -gt 0 ]; do
  [ $# -ge 2 ] || usage
  case "$1" in
    --container) container="$2" ;; --host) host="$2" ;; --port) port="$2" ;;
    --ca) ca="$2" ;; --cert) cert="$2" ;; --key) key="$2" ;; --user) user="$2" ;;
    --dbname) db="$2" ;; *) usage ;;
  esac
  shift 2
done
for v in container host port ca cert key user; do [ -n "${!v}" ] || usage; done
for f in "$ca" "$cert" "$key"; do [ -r "$f" ] || { echo "tls-probe: cannot read $f" >&2; exit 2; }; done

FIPS_VERSION=3.1.2
FIPS_SO=/opt/goat-fips/lib/ossl-modules/fips.so
SERVER_CNF=/opt/goat-fips/openssl.cnf
fails=0
check() { if [ "$2" = 0 ]; then echo "PASS  $1"; else echo "FAIL  $1${3:+: $3}"; fails=$((fails + 1)); fi; }

image="$(docker inspect --format '{{.Config.Image}}' "$container")" || { echo "tls-probe: no container $container" >&2; exit 2; }
pki="$(mktemp -d)"; trap 'rm -rf "$pki"' EXIT
cp "$ca" "$pki/ca.crt"; cp "$cert" "$pki/client.crt"; cp "$key" "$pki/client.key"
chmod 600 "$pki/client.key"
client() { docker run --rm --network host --user "$(id -u):$(id -g)" -e HOME=/tmp -e PGPASSWORD \
             -v "$pki:/pki:ro" --entrypoint "$1" "$image" "${@:2}"; }

# --- Part 1: the module in the running server --------------------------------------------
pm="$(docker exec "$container" sh -c 'head -1 "$PGDATA/postmaster.pid"' 2>/dev/null)"
maps="$(docker exec "$container" cat "/proc/$pm/maps" 2>/dev/null | grep -o '/[^ ]*fips\.so' | sort -u)"
if [ "$maps" = "$FIPS_SO" ]; then r=0; else r=1; fi
check "the postmaster maps $FIPS_SO and no other fips.so" $r "${maps:-none}"
docker exec "$container" sh -c "tr '\\0' '\\n' < /proc/$pm/environ" 2>/dev/null | grep -qx "OPENSSL_CONF=$SERVER_CNF"
check "the postmaster runs with OPENSSL_CONF=$SERVER_CNF" $?
providers="$(docker exec -e OPENSSL_CONF="$SERVER_CNF" "$container" openssl list -providers 2>&1)"
printf '%s\n' "$providers" | awk -v v="$FIPS_VERSION" '
  /^  [a-z]/ { p = $1 } p == "fips" && $1 == "version:" && $2 == v { ver = 1 }
  p == "fips" && $1 == "status:" && $2 == "active" { act = 1 } p == "default" { dflt = 1 }
  END { exit !(ver && act && !dflt) }'
check "the server's configuration loads fips $FIPS_VERSION and base, not default" $?

# --- Part 2: an approved handshake ---------------------------------------------------------
cs="host=$host port=$port dbname=$db sslrootcert=/pki/ca.crt"
row() { client psql "$cs $1" -Atc "select ssl, version, cipher, client_dn from pg_stat_ssl where pid = pg_backend_pid()" 2>&1; }
got="$(row "user=$user sslmode=verify-full sslcert=/pki/client.crt sslkey=/pki/client.key")"
want="t|TLSv1.3|TLS_AES_256_GCM_SHA384|"
case "$got" in "$want"*CN=*) r=0 ;; *) r=1 ;; esac
check "verify-full with the client certificate: TLS 1.3, AES-256-GCM, client DN" $r "$got"
sc() { echo | timeout 15 docker run --rm -i --network host --user "$(id -u):$(id -g)" -v "$pki:/pki:ro" \
         --entrypoint openssl "$image" s_client -starttls postgres -connect "$host:$port" \
         -servername "$host" -verify_hostname "$host" -CAfile /pki/ca.crt -cert /pki/client.crt -key /pki/client.key "$@" 2>&1; }
out="$(sc -groups P-256)"
printf '%s\n' "$out" | grep -q -E 'Negotiated TLS1\.3 group: (P-256|prime256v1|secp256r1)|(Peer|Server) Temp Key: ECDH, prime256v1'
check "ECDHE on P-256 negotiated" $? "$(printf '%s\n' "$out" | grep -E 'group|Temp Key' | head -1)"
printf '%s\n' "$out" | grep -q 'Verify return code: 0 (ok)'
check "the server certificate verifies against the CA for $host" $?

# --- Part 3: refusals ----------------------------------------------------------------------
# refused OUTPUT ACCEPTED_ERE: 0 when s_client did not reach ACCEPTED_ERE and reported a TLS
# error or alert, 1 otherwise.
refused() { ! printf '%s\n' "$1" | grep -q -E "$2" && printf '%s\n' "$1" | grep -q -i -E 'alert|:error:'; }
# Each refusal passes only on its own reason: the server's FATAL for a connection, a TLS
# error or alert for a handshake. Any other failure (no route, a client error) fails it.
got="$(row "user=$user sslmode=disable")"
case "$got" in *"pg_hba.conf rejects connection"*) r=0 ;; *) r=1 ;; esac
check "sslmode=disable refused" $r "$got"
got="$(row "user=$user sslmode=verify-full")"
case "$got" in *"connection requires a valid client certificate"*) r=0 ;; *) r=1 ;; esac
check "no client certificate refused" $r "$got"
# On a password rule with clientcert=verify-full the server checks the CN after the password,
# and the client sees only the password failure; the CN mismatch is in the server's log.
cn_log='certificate validation (clientcert=verify-full) failed for user "postgres": CN mismatch'
n0="$(docker logs "$container" 2>&1 | grep -c -F "$cn_log")"
got="$(row "user=postgres sslmode=verify-full sslcert=/pki/client.crt sslkey=/pki/client.key")"
n1="$(docker logs "$container" 2>&1 | grep -c -F "$cn_log")"
case "$got" in *"password authentication failed for user \"postgres\""*) if [ "$n1" -gt "$n0" ]; then r=0; else r=1; fi ;; *) r=1 ;; esac
check "the client certificate presented for the role postgres refused" $r "$got"
out="$(sc -ciphersuites TLS_CHACHA20_POLY1305_SHA256)"
refused "$out" 'Cipher is TLS_CHACHA20'; r=$?
check "a ChaCha20-Poly1305-only client refused" $r
out="$(sc -groups X25519)"
refused "$out" 'Cipher is TLS_'; r=$?
check "an X25519-only client refused" $r
out="$(sc -tls1_2)"
refused "$out" 'Cipher is [A-Z]'; r=$?
check "a TLS 1.2 client refused" $r
bad="$(client psql "$cs user=$user sslmode=verify-full sslcert=/pki/client.crt sslkey=/pki/client.key" -Atc \
         "select count(*) from pg_stat_ssl s join pg_stat_activity a using (pid) where a.client_addr is not null and (not s.ssl or s.client_dn is null)" 2>&1)"
[ "$bad" = 0 ]; check "every TCP connection in pg_stat_ssl has TLS and a client DN" $? "$bad"

[ "$fails" = 0 ] || exit 1
exit 0
