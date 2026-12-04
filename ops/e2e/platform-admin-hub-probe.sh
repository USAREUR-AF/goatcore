#!/usr/bin/env bash
# platform-admin-hub-probe.sh: on a running goatnet of two or more sites, show
# that a platform admin is made only at the hub (ADR 1205 D10), and that away
# from the hub the highest tier granted is IAM-ADMIN.
#
# Checks, each printed PASS or FAIL:
#   hub-named       both sites' Kratos databases name the same hub (goat_hub_site)
#   api-platform    a platform-admin invite through the console's machine API is
#                   refused at both sites: no key makes one anywhere
#   api-iam         an iam-admin invite is accepted at the site away from the hub
#                   (the invite is revoked straight after)
#   db-site         adding PLATFORM-ADMIN to an identity the site owns, written
#                   at the site away from the hub, is refused by the guard trigger
#   db-hub          the same write at the hub, to an identity the hub owns, is
#                   accepted
#   replicated      (--replicate only) a grant committed at the hub reaches the
#                   other site intact and adds no goat_ceiling_refused row; the
#                   grant is then removed at the hub
#
# db-site and db-hub run inside a transaction that is rolled back, so they leave
# nothing behind. --replicate commits a grant to a synthetic identity: use it
# only on a goatnet built for the test.
#
# The console refusal itself (platform_admin_hub.go) is on the web path only,
# behind a PLATFORM-ADMIN login with step-up; this script does not log in.
#
# Configuration, from the environment:
#   HUB_PSQL, SITE_PSQL   a command that runs psql on that site's Kratos
#                         database, reading SQL on stdin, as a superuser, e.g.
#                         "ssh zagros-a docker exec -i ory-postgres psql -U postgres -d kratos"
#   HUB_CONSOLE_URL, SITE_CONSOLE_URL   each site's console, e.g. https://id.zagros-a.example.org
#   HUB_CONSOLE_KEY, SITE_CONSOLE_KEY   an operator key each console accepts
#   GOATNET               the goatnet's slug, for the invites' env
#   PROBE_IDENTITY        (--replicate only) the id of a synthetic identity the
#                         hub owns that holds no PLATFORM-ADMIN
#
# Exit 0 when every check run passed, 1 when one failed, 2 on bad configuration.
set -uo pipefail

replicate=0
case "${1:-}" in
  --replicate) replicate=1 ;;
  "") ;;
  *) echo "usage: $0 [--replicate]" >&2; exit 2 ;;
esac

missing=""
for v in HUB_PSQL SITE_PSQL HUB_CONSOLE_URL SITE_CONSOLE_URL HUB_CONSOLE_KEY SITE_CONSOLE_KEY GOATNET; do
  [ -n "${!v:-}" ] || missing="$missing $v"
done
[ "$replicate" = 0 ] || [ -n "${PROBE_IDENTITY:-}" ] || missing="$missing PROBE_IDENTITY"
if [ -n "$missing" ]; then
  echo "set:$missing (see the head of $0)" >&2
  exit 2
fi

failed=0
pass() { echo "PASS $1: $2"; }
fail() { echo "FAIL $1: $2"; failed=1; }

# sql <HUB|SITE>: run stdin through that site's psql; output and errors together.
sql() {
  local cmd
  if [ "$1" = HUB ]; then cmd=$HUB_PSQL; else cmd=$SITE_PSQL; fi
  # The command is the operator's, word-split on purpose.
  # shellcheck disable=SC2086
  $cmd -X -qtA -v ON_ERROR_STOP=1 2>&1
}

# invite <HUB|SITE> <tier>: POST an invite; prints "<http status> <body>".
invite() {
  local url key
  if [ "$1" = HUB ]; then url=$HUB_CONSOLE_URL; key=$HUB_CONSOLE_KEY; else url=$SITE_CONSOLE_URL; key=$SITE_CONSOLE_KEY; fi
  curl -sS -o /dev/stdout -w '\n%{http_code}' -X POST "${url%/}/api/onboard/invite" \
    -H "Authorization: Bearer $key" -H 'Content-Type: application/json' \
    --data "{\"env\":\"$GOATNET\",\"tier\":\"$2\",\"note\":\"platform-admin-hub-probe\",\"ttl_hours\":1}" \
    | awk '{ lines[NR] = $0 } END { body = ""; for (i = 1; i < NR; i++) body = body lines[i]; print lines[NR], body }'
}

revoke() { # revoke <HUB|SITE> <invite id>
  local url key
  if [ "$1" = HUB ]; then url=$HUB_CONSOLE_URL; key=$HUB_CONSOLE_KEY; else url=$SITE_CONSOLE_URL; key=$SITE_CONSOLE_KEY; fi
  curl -sS -o /dev/null -w '%{http_code}' -X POST "${url%/}/api/onboard/invites/$2/revoke" -H "Authorization: Bearer $key"
}

# ---- hub-named -------------------------------------------------------------
hub_at_hub=$(echo "SELECT coalesce(goat_hub_name(), '') || ' ' || coalesce(goat_local_node(), '');" | sql HUB)
hub_at_site=$(echo "SELECT coalesce(goat_hub_name(), '') || ' ' || coalesce(goat_local_node(), '');" | sql SITE)
read -r hub hub_node <<<"$hub_at_hub"
read -r site_hub site_node <<<"$hub_at_site"
if [ -n "$hub" ] && [ "$hub" = "$site_hub" ] && [ -n "$site_node" ] && [ "$site_node" != "$hub_node" ] \
   && [ "$(echo "SELECT goat_is_hub_node(goat_local_node());" | sql HUB)" = t ] \
   && [ "$(echo "SELECT goat_is_hub_node(goat_local_node());" | sql SITE)" = f ]; then
  pass hub-named "hub $hub; hub node $hub_node, other site's node $site_node"
else
  fail hub-named "at the hub: '$hub_at_hub'; at the other site: '$hub_at_site'"
  echo "the remaining checks need both sites to name the same hub" >&2
  exit 1
fi

# ---- api-platform ----------------------------------------------------------
for where in SITE HUB; do
  read -r code body <<<"$(invite "$where" platform-admin)"
  if [ "$code" = 403 ] && grep -q 'refused' <<<"$body"; then
    pass "api-platform $where" "403: $(cut -c1-160 <<<"$body")"
  else
    fail "api-platform $where" "expected 403 refused, got $code: $(cut -c1-200 <<<"$body")"
    id=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("id",""))' "$body" 2>/dev/null)
    [ -z "$id" ] || echo "     revoked the invite it made: $(revoke "$where" "$id")"
  fi
done

# ---- api-iam ---------------------------------------------------------------
read -r code body <<<"$(invite SITE iam-admin)"
id=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("id",""))' "$body" 2>/dev/null)
if [ "$code" = 201 ] && [ -n "$id" ]; then
  pass api-iam "201 at the other site, invite $id; revoke: $(revoke SITE "$id")"
else
  fail api-iam "expected 201, got $code: $(cut -c1-200 <<<"$body")"
fi

# ---- db-site, db-hub -------------------------------------------------------
# An identity this site owns (D6), holding no PLATFORM-ADMIN, so the D6 owner
# trigger lets the write through and the D10 guard decides.
owned_here="SELECT id FROM identities
  WHERE goat_is_this_node(goat_identity_owner(metadata_admin))
    AND NOT coalesce(metadata_public -> 'groups', '[]'::jsonb) ? 'PLATFORM-ADMIN'
  ORDER BY created_at LIMIT 1"
grant_and_read() { # the grant to one owned identity, then its groups; rolled back
  cat <<SQL
BEGIN;
CREATE TEMP TABLE probe_target ON COMMIT DROP AS $owned_here;
SELECT 'identity ' || id FROM probe_target;
UPDATE identities SET metadata_public = jsonb_set(coalesce(metadata_public, '{}'::jsonb), '{groups}',
    coalesce(metadata_public -> 'groups', '[]'::jsonb) || '["PLATFORM-ADMIN"]'::jsonb)
  WHERE id = (SELECT id FROM probe_target);
SELECT 'groups ' || (metadata_public -> 'groups')::text FROM identities WHERE id = (SELECT id FROM probe_target);
ROLLBACK;
SQL
}

out=$(grant_and_read | sql SITE)
if ! grep -q '^identity ' <<<"$out"; then
  fail db-site "no identity owned at $site_node without PLATFORM-ADMIN to try: $out"
elif grep -q "only the hub ($hub) makes a platform admin" <<<"$out"; then
  pass db-site "$(grep '^identity ' <<<"$out"): $(grep -o 'platform admin refused.*' <<<"$out" | head -1)"
else
  fail db-site "expected the guard's refusal, got: $(tr '\n' ' ' <<<"$out" | cut -c1-300)"
fi

out=$(grant_and_read | sql HUB)
if ! grep -q '^identity ' <<<"$out"; then
  fail db-hub "no identity owned at $hub_node without PLATFORM-ADMIN to try: $out"
elif grep -q '^groups .*"PLATFORM-ADMIN"' <<<"$out" && ! grep -q 'ERROR' <<<"$out"; then
  pass db-hub "$(grep '^identity ' <<<"$out"): $(grep '^groups ' <<<"$out") (rolled back)"
else
  fail db-hub "expected the grant accepted, got: $(tr '\n' ' ' <<<"$out" | cut -c1-300)"
fi

# ---- replicated ------------------------------------------------------------
if [ "$replicate" = 1 ]; then
  refused_before=$(echo "SELECT count(*) FROM goat_ceiling_refused;" | sql SITE)
  out=$(sql HUB <<SQL
UPDATE identities SET metadata_public = jsonb_set(coalesce(metadata_public, '{}'::jsonb), '{groups}',
    coalesce(metadata_public -> 'groups', '[]'::jsonb) || '["PLATFORM-ADMIN"]'::jsonb)
  WHERE id = '$PROBE_IDENTITY'
    AND goat_is_this_node(goat_identity_owner(metadata_admin))
    AND NOT coalesce(metadata_public -> 'groups', '[]'::jsonb) ? 'PLATFORM-ADMIN'
  RETURNING 'granted';
SQL
)
  if [ "$out" != granted ]; then
    fail replicated "the grant at the hub did not apply to $PROBE_IDENTITY (owned by the hub, without PLATFORM-ADMIN?): $out"
  else
    arrived=""
    for _ in $(seq 1 30); do
      arrived=$(echo "SELECT coalesce(metadata_public -> 'groups', '[]'::jsonb) ? 'PLATFORM-ADMIN' FROM identities WHERE id = '$PROBE_IDENTITY';" | sql SITE)
      [ "$arrived" = t ] && break
      sleep 2
    done
    refused_after=$(echo "SELECT count(*) FROM goat_ceiling_refused;" | sql SITE)
    if [ "$arrived" = t ] && [ "$refused_after" = "$refused_before" ]; then
      pass replicated "the hub's grant reached $site_node with PLATFORM-ADMIN; goat_ceiling_refused stayed at $refused_after"
    else
      fail replicated "at $site_node: PLATFORM-ADMIN '$arrived' after 60 s; goat_ceiling_refused $refused_before -> $refused_after"
    fi
    removed=$(sql HUB <<SQL
UPDATE identities SET metadata_public = jsonb_set(metadata_public, '{groups}',
    (SELECT coalesce(jsonb_agg(g), '[]'::jsonb) FROM jsonb_array_elements(metadata_public -> 'groups') g
      WHERE g <> '"PLATFORM-ADMIN"'::jsonb))
  WHERE id = '$PROBE_IDENTITY' RETURNING 'removed';
SQL
)
    echo "     the grant removed at the hub: $removed"
  fi
fi

exit "$failed"
