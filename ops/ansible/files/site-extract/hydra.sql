-- goatbuilder extract: a site's own OAuth clients by reference, those whose id
-- ends in -<site_id> (docs/design/phoenix-site-extract.md §2.3). Never
-- client_secret; never hydra_jwk.
-- psql variable: suffix, "-<site_id>".
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SELECT coalesce(jsonb_agg(jsonb_build_object('id', c.id, 'scope', c.scope, 'redirect_uris', c.redirect_uris) ORDER BY c.id), '[]'::jsonb)
  FROM public.hydra_client c
 WHERE right(c.id, length(:'suffix')) = :'suffix';
COMMIT;
