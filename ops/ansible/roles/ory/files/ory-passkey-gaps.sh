#!/usr/bin/env bash
# ory-passkey-gaps.sh [<postgres container>]: who could not sign in without a password?
#
# Lists every active Kratos identity that holds no passwordless WebAuthn
# credential, one `<id> <email>` line each. It reads named columns of the
# kratos database in the site's Ory Postgres (default container postgres-a):
# identities.id, state and traits->>'email', and for each identity_credentials
# row of the `webauthn` type the JSON path config -> 'credentials' -> n ->>
# 'is_passwordless'. identity_credentials replicates, so any site reads the
# whole goatnet. A WebAuthn credential registered while WebAuthn was a second
# factor has is_passwordless false and does not count.
#
# The ory role runs it before it lets a goatnet turn passwords off
# (ory_kratos_password_enabled: false, ADR 1319 decision 11).
#
#   exit 0  none
#   exit 1  one or more, listed on stdout
#   exit 2  the database could not be read; nothing was checked (stderr says why)
set -euo pipefail
pg="${1:-postgres-a}"
sql="
SELECT i.id::text || ' ' || coalesce(i.traits ->> 'email', '')
FROM public.identities i
WHERE i.state = 'active'
  AND NOT EXISTS (
    SELECT 1
    FROM public.identity_credentials c
    JOIN public.identity_credential_types t ON t.id = c.identity_credential_type_id
    CROSS JOIN LATERAL jsonb_array_elements(coalesce(c.config::jsonb -> 'credentials', '[]'::jsonb)) AS cred
    WHERE c.identity_id = i.id
      AND t.name = 'webauthn'
      AND coalesce((cred ->> 'is_passwordless')::boolean, false))
ORDER BY 1"
if ! out=$(docker exec -u postgres "$pg" psql -U postgres -d kratos -X -v ON_ERROR_STOP=1 -tAq \
             -c "SET search_path = pg_catalog; SET ROLE NONE;" -c "$sql" 2>&1); then
  echo "cannot read identities from the kratos database of container $pg: $(printf '%s' "$out" | tr '\n' ' ')" >&2
  exit 2
fi
if [ -n "$out" ]; then
  printf '%s\n' "$out"
  exit 1
fi
exit 0
