-- Schema version 14: every registry function reads the registry's own tables,
-- whatever temporary table a session has. The portal's login may make
-- temporary tables (the start fills and the enrolment marker need them), and a
-- name that a function resolves through the caller's search_path finds a
-- temporary table of that name first. So each function in the registry's
-- schema whose search_path does not already end in pg_temp gets the one
-- versions 12 and 13 give their own: pg_catalog, the registry's schema, then
-- pg_temp. The installer refuses a registry whose functions do not all end
-- their search_path in pg_temp (files/registry-schema.sh, GB-538), so a later
-- version pins its own functions.
DO $$
DECLARE f regprocedure;
BEGIN
  FOR f IN
    SELECT p.oid::regprocedure FROM pg_catalog.pg_proc p
     WHERE p.pronamespace = current_schema()::regnamespace
       AND p.prokind IN ('f', 'p')
       AND NOT EXISTS (SELECT 1 FROM pg_catalog.unnest(coalesce(p.proconfig, '{}'::text[])) c
                        WHERE c ~ '^search_path=.*pg_temp$')
  LOOP
    EXECUTE pg_catalog.format('ALTER FUNCTION %s SET search_path = pg_catalog, %I, pg_temp', f, current_schema());
  END LOOP;
END $$;
