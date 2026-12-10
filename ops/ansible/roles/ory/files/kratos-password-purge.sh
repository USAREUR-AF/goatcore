#!/usr/bin/env bash
# kratos-password-purge.sh [<postgres container>]: delete the stored password
# hashes of the identities this site owns (ADR 1319 decision 11, "The stored
# hashes"). The ory role runs it at every site once ory_kratos_password_enabled
# is false and Kratos runs with the password method off.
#
# A credential changes only at its identity's owner (ADR 1205 D6:
# goat_owner_creds refuses the delete at any other site), so each site deletes
# the rows of the identities it owns, read with goat_identity_owner and
# goat_is_this_node from hub-authority/kratos.sql, and replication carries the
# deletes to every site. Where those functions are not installed or the
# database has no Spock node, there is one site and it owns every identity.
# Each row's identifiers go with it (ON DELETE CASCADE).
#
# Prints `deleted <n>` and `remaining <n>` (password rows left in this
# database, owned by other sites until they run it too).
#   exit 0  ran
#   exit 2  the database could not be written or read (stderr says why)
set -euo pipefail
pg="${1:-postgres-a}"
sql="
SET search_path = pg_catalog;
SET ROLE NONE;
DO \$\$
DECLARE
  owner_aware boolean := to_regprocedure('public.goat_identity_owner(jsonb)') IS NOT NULL
                     AND to_regprocedure('public.goat_is_this_node(text)') IS NOT NULL
                     AND to_regprocedure('public.goat_local_node()') IS NOT NULL;
  local_node text;
  n bigint;
BEGIN
  IF owner_aware THEN
    EXECUTE 'SELECT public.goat_local_node()' INTO local_node;
  END IF;
  IF owner_aware AND local_node IS NOT NULL THEN
    EXECUTE 'DELETE FROM public.identity_credentials c
               USING public.identity_credential_types t, public.identities i
              WHERE t.id = c.identity_credential_type_id AND t.name = ''password''
                AND i.id = c.identity_id
                AND public.goat_is_this_node(public.goat_identity_owner(i.metadata_admin::jsonb))';
  ELSE
    DELETE FROM public.identity_credentials c
     USING public.identity_credential_types t
     WHERE t.id = c.identity_credential_type_id AND t.name = 'password';
  END IF;
  GET DIAGNOSTICS n = ROW_COUNT;
  RAISE NOTICE 'deleted %', n;
END \$\$;
SELECT 'remaining ' || count(*) FROM public.identity_credentials c
  JOIN public.identity_credential_types t ON t.id = c.identity_credential_type_id
 WHERE t.name = 'password';"
if ! out=$(docker exec -u postgres "$pg" psql -U postgres -d kratos -X -v ON_ERROR_STOP=1 -tAq -c "$sql" 2>&1); then
  echo "cannot purge password rows in the kratos database of container $pg: $(printf '%s' "$out" | tr '\n' ' ')" >&2
  exit 2
fi
printf '%s\n' "$out" | sed -n 's/^NOTICE: *//p; /^remaining /p'
