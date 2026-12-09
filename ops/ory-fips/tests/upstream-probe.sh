#!/usr/bin/env bash
# Probe for client certificates between the Ory programs (row 7 of
# docs/design/validated-encryption-every-hop.md), against the built images.
#
# Usage: ops/ory-fips/tests/upstream-probe.sh <kratos-image> <hydra-image>
#
# It proves, against running containers:
#   A. Per-port client lists (client_auth.go, GOAT_TLS_CLIENT_SPIFFE_IDS_<port>).
#      Hydra serves TLS on 4444 and 4445 with a client list per port: Kratos's
#      ID is on the 4445 list only. Kratos's certificate is accepted on 4445
#      and refused on 4444; the probe's own ID, on both lists, is accepted on
#      both; no certificate is refused on both.
#   B. Kratos's outbound client certificate (upstream_mtls.go, ory/x patched by
#      ox-patch.sh). Kratos with oauth2_provider.url https://hydra:4445 and
#      GOAT_TLS_UPSTREAM_* naming hydra:4445=spiffe://example.org/hydra takes a
#      login_challenge from a real Hydra authorization request: Kratos asks
#      Hydra admin for the login request over mutual TLS, and the login flow it
#      creates carries Hydra's login request for that client. Two controls fail
#      the same request: Kratos expecting another SPIFFE ID from hydra:4445
#      (Kratos refuses Hydra's certificate), and Kratos holding a certificate
#      whose ID is not on Hydra's 4445 list (Hydra refuses Kratos's).
#   C. The Kratos binary names the patched ory/x in its build information.
#
# The database connection is local to the probe and plain.
#
# Needs: docker, openssl, curl, python3. Runs on bash 3.2.
set -euo pipefail

KRATOS_IMAGE="${1:?usage: upstream-probe.sh <kratos-image> <hydra-image>}"
HYDRA_IMAGE="${2:?usage: upstream-probe.sh <kratos-image> <hydra-image>}"
PG_IMAGE="${PG_IMAGE:-postgres:16.4@sha256:e62fbf9d3e2b49816a32c400ed2dba83e3b361e6833e624024309c35d334b412}"

HP="${HYDRA_PUBLIC_PORT:-24744}"
HA="${HYDRA_ADMIN_PORT:-24745}"
KP_OK="${KRATOS_PORT_OK:-24733}"
KP_WRONGID="${KRATOS_PORT_WRONGID:-24736}"
KP_UNLISTED="${KRATOS_PORT_UNLISTED:-24739}"

TD="spiffe://example.org"
TAG="ory-upstream-probe-$$"
WORK="$(mktemp -d)"
NET="$TAG"
FAILS=0
KRATOS_RUNS="ok wrongid unlisted"

pass() { printf 'PASS  %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; FAILS=$((FAILS + 1)); }
die() { printf 'FATAL %s\n' "$*"; exit 1; }

cleanup() {
    rc=$?
    if [ "$rc" -ne 0 ] || [ "$FAILS" -ne 0 ]; then
        for c in pg hydra $(for k in $KRATOS_RUNS; do echo "kratos-$k"; done); do
            echo "--- last log lines: $c"
            docker logs --tail 30 "$TAG-$c" 2>&1 || true
        done
    fi
    for c in hydra pg $(for k in $KRATOS_RUNS; do echo "kratos-$k"; done); do
        docker rm -f "$TAG-$c" >/dev/null 2>&1 || true
    done
    docker network rm "$NET" >/dev/null 2>&1 || true
    rm -rf "$WORK"
}
trap cleanup EXIT

rand() { openssl rand -hex 16; }

# --- certificates: one CA (the SPIFFE bundle) and SVID-shaped leaves ----------
cd "$WORK"
mkdir -p ory
openssl ecparam -name prime256v1 -genkey -noout -out ory/ca.key 2>/dev/null
openssl req -x509 -new -key ory/ca.key -sha256 -days 1 -subj "/CN=upstream-probe CA" -out ory/ca.pem 2>/dev/null
leaf() { # <name> <subjectAltName>: ory/<name>.key, ory/<name>.crt
    openssl ecparam -name prime256v1 -genkey -noout -out "ory/$1.key" 2>/dev/null
    openssl req -new -key "ory/$1.key" -subj "/CN=$1" -out "$1.csr" 2>/dev/null
    printf 'subjectAltName=%s\nextendedKeyUsage=serverAuth,clientAuth\n' "$2" > "$1.cnf"
    openssl x509 -req -in "$1.csr" -CA ory/ca.pem -CAkey ory/ca.key -CAcreateserial -days 1 -sha256 \
        -extfile "$1.cnf" -out "ory/$1.crt" 2>/dev/null
}
leaf hydra "URI:$TD/hydra,DNS:hydra,IP:127.0.0.1"
leaf kratos "URI:$TD/kratos"
leaf stranger "URI:$TD/stranger"
leaf prober "URI:$TD/prober"
rm -f ory/ca.key
chmod 0644 ory/*

# --- configuration ------------------------------------------------------------
cat > ory/identity.schema.json <<'EOF'
{"$id":"probe","$schema":"http://json-schema.org/draft-07/schema#","type":"object","properties":{"traits":{"type":"object","properties":{"email":{"type":"string","format":"email","ory.sh/kratos":{"credentials":{"password":{"identifier":true}}}}},"required":["email"],"additionalProperties":false}}}
EOF
cat > ory/kratos.yaml <<'EOF'
version: v1.3.1
serve:
  public: { base_url: "http://127.0.0.1:4433/" }
  admin: { base_url: "http://kratos:4434/" }
selfservice:
  default_browser_return_url: http://127.0.0.1:4433/
  flows:
    login: { ui_url: "http://127.0.0.1:9/login" }
    error: { ui_url: "http://127.0.0.1:9/error" }
  methods:
    password:
      enabled: true
      config: { haveibeenpwned_enabled: false }
identity:
  default_schema_id: probe
  schemas:
    - { id: probe, url: "file:///etc/config/identity.schema.json" }
oauth2_provider:
  url: https://hydra:4445
courier:
  smtp: { connection_uri: "smtp://127.0.0.1:1025/?disable_starttls=true" }
log: { level: info }
EOF
cat > ory/hydra.yaml <<EOF
serve:
  tls:
    enabled: true
    cert: { path: /etc/config/hydra.crt }
    key: { path: /etc/config/hydra.key }
urls:
  self:
    issuer: https://127.0.0.1:${HP}/
  login: http://127.0.0.1:9/login
  consent: http://127.0.0.1:9/consent
oauth2:
  hashers:
    algorithm: pbkdf2
log: { level: info }
EOF

PGPW="$(rand)"
SECRETS_COOKIE="$(rand)"
SECRETS_CIPHER="$(rand)"
SECRETS_SYSTEM="$(rand)$(rand)"
export POSTGRES_PASSWORD="$PGPW" SECRETS_COOKIE SECRETS_CIPHER SECRETS_SYSTEM

# --- bring-up -----------------------------------------------------------------
docker network create "$NET" >/dev/null
docker run -d --name "$TAG-pg" --network "$NET" --network-alias pg -e POSTGRES_PASSWORD "$PG_IMAGE" >/dev/null
i=0
until docker exec "$TAG-pg" pg_isready -U postgres -h 127.0.0.1 >/dev/null 2>&1; do
    i=$((i + 1)); [ "$i" -lt 60 ] || die "postgres did not become ready"; sleep 1
done
for db in kratos hydra; do
    docker exec -u postgres "$TAG-pg" psql -q -U postgres -c "CREATE DATABASE $db" >/dev/null
done

ory_run() { # <image> <db> <extra docker args...> -- <command...>
    image="$1"; db="$2"; shift 2
    args=(); while [ "$1" != "--" ]; do args+=("$1"); shift; done; shift
    DSN="postgres://postgres:${PGPW}@pg:5432/${db}?sslmode=disable" docker run "${args[@]}" --network "$NET" \
        -e DSN -e SECRETS_COOKIE -e SECRETS_CIPHER -e SECRETS_SYSTEM -v "$WORK/ory:/etc/config:ro" "$image" "$@"
}

ory_run "$KRATOS_IMAGE" kratos --rm -- migrate -c /etc/config/kratos.yaml sql -e --yes >/dev/null \
    || die "kratos migrate failed"
ory_run "$HYDRA_IMAGE" hydra --rm -- migrate -c /etc/config/hydra.yaml sql -e --yes >/dev/null \
    || die "hydra migrate failed"
pass "kratos and hydra migrations ran"

# Hydra: public 4444 takes the default list (the prober), admin 4445 its own
# (Kratos and the prober).
ory_run "$HYDRA_IMAGE" hydra -d --name "$TAG-hydra" --network-alias hydra \
    -e GOAT_TLS_CLIENT_CA_FILE=/etc/config/ca.pem \
    -e "GOAT_TLS_CLIENT_SPIFFE_IDS=$TD/prober" \
    -e "GOAT_TLS_CLIENT_SPIFFE_IDS_4445=$TD/kratos,$TD/prober" \
    -p "127.0.0.1:${HP}:4444" -p "127.0.0.1:${HA}:4445" -- serve -c /etc/config/hydra.yaml all >/dev/null

# Kratos three times, each with its SVID settings: ok (its own certificate,
# Hydra's real ID), wrongid (expects another ID from hydra:4445), unlisted
# (holds a certificate whose ID is not on Hydra's 4445 list).
kratos_up() { # <run> <cert name> <expected hydra id> <host port>
    ory_run "$KRATOS_IMAGE" kratos -d --name "$TAG-kratos-$1" \
        -e GOAT_TLS_UPSTREAM_CERT_FILE="/etc/config/$2.crt" \
        -e GOAT_TLS_UPSTREAM_KEY_FILE="/etc/config/$2.key" \
        -e GOAT_TLS_UPSTREAM_CA_FILE=/etc/config/ca.pem \
        -e GOAT_TLS_UPSTREAM_SPIFFE_IDS="hydra:4445=$3" \
        -p "127.0.0.1:$4:4433" -- serve -c /etc/config/kratos.yaml >/dev/null
}
kratos_up ok kratos "$TD/hydra" "$KP_OK"
kratos_up wrongid kratos "$TD/not-hydra" "$KP_WRONGID"
kratos_up unlisted stranger "$TD/hydra" "$KP_UNLISTED"

HC=(curl -sS --max-time 30 --cacert "$WORK/ory/ca.pem" --cert "$WORK/ory/prober.crt" --key "$WORK/ory/prober.key")
i=0
until "${HC[@]}" -fo /dev/null "https://127.0.0.1:${HA}/health/ready" 2>/dev/null \
    && "${HC[@]}" -fo /dev/null "https://127.0.0.1:${HP}/health/ready" 2>/dev/null; do
    i=$((i + 1)); [ "$i" -lt 90 ] || die "hydra did not become ready over mutual TLS"; sleep 1
done
for k in $KRATOS_RUNS; do
    case "$k" in ok) p="$KP_OK" ;; wrongid) p="$KP_WRONGID" ;; unlisted) p="$KP_UNLISTED" ;; esac
    i=0
    until curl -sSf -o /dev/null --max-time 5 "http://127.0.0.1:$p/health/ready" 2>/dev/null; do
        i=$((i + 1)); [ "$i" -lt 90 ] || die "kratos ($k) did not become ready"; sleep 1
    done
done
pass "hydra ready over mutual TLS; three kratos ready"

# --- A. per-port client lists ---------------------------------------------------
answers() { # <port> [<cert name>]: succeeds when /health/ready answers 200
    if [ -n "${2:-}" ]; then
        curl -sSf -o /dev/null --max-time 10 --cacert "$WORK/ory/ca.pem" \
            --cert "$WORK/ory/$2.crt" --key "$WORK/ory/$2.key" "https://127.0.0.1:$1/health/ready" 2>/dev/null
    else
        curl -sSf -o /dev/null --max-time 10 --cacert "$WORK/ory/ca.pem" "https://127.0.0.1:$1/health/ready" 2>/dev/null
    fi
}
answers "$HA" kratos && pass "hydra admin (4445, own list) accepts Kratos's certificate" \
    || fail "hydra admin (4445) refuses Kratos's certificate"
answers "$HP" kratos && fail "hydra public (4444, default list) accepts Kratos's certificate" \
    || pass "hydra public (4444, default list) refuses Kratos's certificate"
answers "$HA" prober && answers "$HP" prober && pass "the prober's ID, on both lists, is accepted on both ports" \
    || fail "the prober's certificate is refused on a port whose list names it"
answers "$HA" stranger && fail "hydra admin accepts an ID on no list" || pass "hydra admin refuses an ID on no list"
answers "$HA" && fail "hydra admin answers without a client certificate" || pass "hydra admin refuses no client certificate"
answers "$HP" && fail "hydra public answers without a client certificate" || pass "hydra public refuses no client certificate"

# --- B. Kratos's outbound client certificate --------------------------------------
"${HC[@]}" -f -o "$WORK/client.json" -H 'Content-Type: application/json' \
    -d '{"client_id":"upstream-probe","client_name":"upstream-probe","grant_types":["authorization_code"],"response_types":["code"],"scope":"openid","redirect_uris":["http://127.0.0.1:9/cb"],"token_endpoint_auth_method":"none"}' \
    "https://127.0.0.1:${HA}/admin/clients" || die "could not create the OAuth2 client on hydra admin"

challenge() { # prints a fresh login_challenge from a Hydra authorization request
    loc="$("${HC[@]}" -o /dev/null -D - \
        "https://127.0.0.1:${HP}/oauth2/auth?client_id=upstream-probe&response_type=code&scope=openid&redirect_uri=http%3A%2F%2F127.0.0.1%3A9%2Fcb&state=$(rand)" \
        | sed -n 's/^[Ll]ocation: *//p' | tr -d '\r' | head -1)"
    python3 -I -c 'import sys,urllib.parse as u; print(u.parse_qs(u.urlsplit(sys.argv[1]).query)["login_challenge"][0])' "$loc"
}
login_flow() { # <kratos host port>: prints the flow id Kratos redirected to, or nothing
    c="$(challenge)" || return 0
    rm -f "$WORK/jar"
    loc="$(curl -sS -c "$WORK/jar" -o /dev/null -D - --max-time 30 \
        "http://127.0.0.1:$1/self-service/login/browser?login_challenge=$c" \
        | sed -n 's/^[Ll]ocation: *//p' | tr -d '\r' | head -1)"
    case "$loc" in
        http://127.0.0.1:9/login\?flow=*) printf '%s\n' "${loc#*flow=}" ;;
        *) printf 'redirect to %s\n' "${loc:-nothing}" >&2 ;;
    esac
}

# The browser flow reads back with the cookies its creation set (CSRF).
flow="$(login_flow "$KP_OK")"
if [ -n "$flow" ]; then
    client="$(curl -sSf -b "$WORK/jar" --max-time 10 "http://127.0.0.1:$KP_OK/self-service/login/flows?id=$flow" \
        | python3 -I -c 'import json,sys; print(((json.load(sys.stdin).get("oauth2_login_request") or {}).get("client") or {}).get("client_id",""))' || true)"
    if [ "$client" = "upstream-probe" ]; then
        pass "kratos fetched Hydra's login request over mutual TLS (the flow names client upstream-probe)"
    else
        fail "kratos created flow $flow, but it does not carry Hydra's login request for upstream-probe ('$client')"
    fi
else
    fail "kratos with its SVID did not create a login flow from a Hydra login_challenge"
fi

flow="$(login_flow "$KP_WRONGID" 2>/dev/null)"
if [ -z "$flow" ] && docker logs "$TAG-kratos-wrongid" 2>&1 | grep -qF "server certificate URI SANs [$TD/hydra], want exactly $TD/not-hydra"; then
    pass "kratos expecting another ID refuses Hydra's certificate (no flow; log names both IDs)"
else
    fail "kratos expecting another ID from hydra:4445: flow '${flow}', or its log does not name the ID mismatch"
fi

flow="$(login_flow "$KP_UNLISTED" 2>/dev/null)"
if [ -z "$flow" ]; then
    pass "kratos holding an ID not on Hydra's 4445 list gets no flow (Hydra refuses its certificate)"
else
    fail "kratos holding an ID not on Hydra's 4445 list created flow $flow"
fi

# --- C. the build information names the patched ory/x -----------------------------
docker cp -q "$TAG-kratos-ok:/usr/bin/kratos" "$WORK/kratos.bin"
if grep -a -q -F "$(printf '=>\t/goat-ox\t')" "$WORK/kratos.bin"; then
    pass "kratos build information: github.com/ory/x => /goat-ox"
else
    fail "kratos build information does not name the /goat-ox replacement"
fi
rm -f "$WORK/kratos.bin"

echo "upstream-probe: $FAILS failure(s)"
[ "$FAILS" -eq 0 ]
