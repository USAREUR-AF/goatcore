-- Removes the session-end revocations of kratos.sql (ledger kind
-- kratos.sessions) at one site, before that site's guard is rolled back to a
-- copy of kratos.sql without them. Roll back every site: run this at each,
-- then install the older copy at each. The ledger keeps every event. An older
-- copy cannot act on the kind: its re-apply raises on such a row (or, from the
-- copy that added kratos.identity.group, ignores it), so one that reaches a
-- rolled-back site later ends no session there.
-- Idempotent.
BEGIN;
SET LOCAL lock_timeout = '5s';
DROP TRIGGER IF EXISTS goat_capture_sessions ON public.sessions;
-- Peers read this to learn which kinds this site accepts: without it they
-- count this site as accepting no staged kind, and stop recording them.
DROP FUNCTION IF EXISTS goat_revocation_kinds_report();
DO $$
BEGIN
  IF to_regclass('public.goat_revocation_kinds_live') IS NOT NULL THEN
    DELETE FROM public.goat_revocation_kinds_live WHERE kind = 'kratos.sessions';
  END IF;
END $$;
COMMIT;
