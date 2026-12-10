#!/usr/bin/env bash
# The PostgreSQL 18 image's server end of ADR 1325's hybrid key exchange: with
# ssl_groups set as postgres-18.md section 3 writes it, a client that offers
# SecP256r1MLKEM768 negotiates it over TLS 1.3, and a client that offers only
# prime256v1 is still served. The certificate is a throwaway self-signed one;
# the client is the image's own openssl s_client.
# Usage: run.sh <image>
set -euo pipefail
image="${1:?usage: run.sh <image>}"
name="ssl-groups-$$"
trap 'docker rm -fv "$name" >/dev/null 2>&1 || true' EXIT

fails=0
check() { # check <description> <expected> <actual>
  if [ "$2" = "$3" ]; then echo "PASS: $1"; else echo "FAIL: $1: want '$2', got '$3'"; fails=$((fails + 1)); fi
}

docker run -d --name "$name" -e POSTGRES_PASSWORD=ssl-groups "$image" \
  postgres -c config_file=/etc/postgresql/postgresql.conf >/dev/null
ready=no
for _ in $(seq 1 90); do
  if docker exec "$name" pg_isready -q -h 127.0.0.1 -p 5432 2>/dev/null; then ready=yes; break; fi
  [ "$(docker inspect -f '{{.State.Running}}' "$name")" = true ] || break
  sleep 1
done
if [ "$ready" != yes ]; then docker logs "$name" 2>&1 | tail -n 20; echo "ssl-groups: the server did not start"; exit 1; fi

docker exec "$name" sh -c 'cd "$PGDATA" && openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout tls.key -out tls.crt -subj /CN=ssl-groups -days 1 2>/dev/null && chmod 0600 tls.key'
docker exec "$name" psql -U postgres -qX \
  -c "ALTER SYSTEM SET ssl_cert_file = 'tls.crt'" \
  -c "ALTER SYSTEM SET ssl_key_file = 'tls.key'" \
  -c "ALTER SYSTEM SET ssl_groups = 'SecP256r1MLKEM768:prime256v1:secp384r1'" \
  -c "ALTER SYSTEM SET ssl = on" \
  -c "SELECT pg_reload_conf()" >/dev/null
sleep 2
check "the server reads ssl_groups" 'SecP256r1MLKEM768:prime256v1:secp384r1' \
  "$(docker exec "$name" psql -U postgres -AtqXc 'SHOW ssl_groups')"

group() { # group <offered groups>: the group the handshake ended on, or none
  # s_client names a hybrid group on "Negotiated TLS1.3 group:" and a classical
  # one on "Peer Temp Key: ECDH, <group>, <bits> bits".
  docker exec "$name" sh -c "echo | openssl s_client -starttls postgres -groups '$1' -connect 127.0.0.1:5432 2>&1" \
    | sed -n -e 's/^Negotiated TLS1.3 group: //p' -e 's/^Peer Temp Key: ECDH, \([^,]*\),.*/\1/p' \
    | head -n 1 | grep . || echo none
}
check "a client offering the hybrid group first negotiates it" SecP256r1MLKEM768 "$(group SecP256r1MLKEM768:prime256v1)"
check "a client offering only the hybrid group negotiates it" SecP256r1MLKEM768 "$(group SecP256r1MLKEM768)"
check "a client offering only prime256v1 is still served" prime256v1 "$(group prime256v1)"

if [ "$fails" -ne 0 ]; then echo "ssl-groups: $fails FAIL"; exit 1; fi
echo "ssl-groups: PASS"
