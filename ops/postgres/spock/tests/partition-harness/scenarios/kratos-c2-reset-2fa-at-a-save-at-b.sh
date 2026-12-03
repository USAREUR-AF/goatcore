# shellcheck shell=bash disable=SC2034  # sourced by ../run.sh, which reads EXPECT
# Row C46. ADR 1205 D6: a person's second factor is reset only at the owner,
# and the reset holds at every site. Kratos saves an identity by deleting and
# inserting every credential row, with new ids, so another site's save (the
# person's own password change) inserts the second factor it still holds.
#
# Driven by: Kratos's admin API at A (`DELETE /admin/identities/{id}/
# credentials/lookup_secret`, as the id console's reset-2fa sends it), the
# self-service settings flow at B (a password change), B a second later. A
# owns the identity, which holds a password and a set of lookup secrets.
#
# Pass beyond the common conditions: the lookup secrets are gone at both
# sites after heal, the password is kept at both.

EMAIL="o3-$RUN@harness.test"
EXPECT=""

kpub() { # kpub <site> <curl args...>  -> the body from the site's public endpoint
  local s="$1"; shift
  docker run --rm --network "container:$PFX-kratos-$s" --entrypoint curl "$IMAGE" \
    -s -H 'Accept: application/json' -H 'Content-Type: application/json' "$@"
}
login_token() { # login_token <site>  -> a session token, or nothing
  local f
  f=$(kpub "$1" http://127.0.0.1:4433/self-service/login/api | jq -r .id)
  kpub "$1" -d "{\"method\":\"password\",\"identifier\":\"$EMAIL\",\"password\":\"harness-Passw0rd-not-secret\"}" \
    "http://127.0.0.1:4433/self-service/login?flow=$f" | jq -r '.session_token // empty'
}
creds() { # creds <site>  -> the identity's credential types, sorted
  kr "$1" "SELECT string_agg(t.name, ',' ORDER BY t.name) FROM identity_credentials c
             JOIN identity_credential_types t ON t.id = c.identity_credential_type_id
            WHERE c.identity_id = '$(cat "$SCRATCH/id")';"
}

seed() {
  local id i; id=$(kratos_create a "$EMAIL" "O3 person"); echo "$id" > "$SCRATCH/id"
  kr a "INSERT INTO identity_credentials (id, config, identity_credential_type_id, identity_id, nid, created_at, updated_at, version)
        SELECT gen_random_uuid(), '{\"recovery_codes\":[{\"code\":\"o3a-harness\"},{\"code\":\"o3b-harness\"}]}'::json,
               t.id, i.id, i.nid, now(), now(), 0
          FROM identities i, identity_credential_types t
         WHERE i.id = '$id' AND t.name = 'lookup_secret';" >/dev/null
  for i in $(seq 1 40); do [[ "$(creds b)" == lookup_secret,password ]] && break; sleep 1; done
  login_token b > "$SCRATCH/tok"
}
write_a() { kapi a DELETE "/admin/identities/$(cat "$SCRATCH/id")/credentials/lookup_secret" >/dev/null; }
write_b() {
  local tok sf; sleep 1; tok=$(cat "$SCRATCH/tok")
  sf=$(kpub b -H "X-Session-Token: $tok" http://127.0.0.1:4433/self-service/settings/api | jq -r .id)
  kpub b -H "X-Session-Token: $tok" -d '{"method":"password","password":"harness-Passw0rd-3-not-secret"}' \
    "http://127.0.0.1:4433/self-service/settings?flow=$sf" | jq -r '.state // .error.code // "none"' > "$SCRATCH/b-pw"
}

check() {
  local s
  expect_eq "b: the person's password change" "$(cat "$SCRATCH/b-pw")" success
  for s in a b; do expect_eq "$s: credentials" "$(creds "$s")" password; done
}
