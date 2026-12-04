-- Schema version 14: a removed network-admin entitlement holds at every site
-- (inventory rule X6, row P12; design island-mode-multi-writer.md §5.2).
--
-- Clearing machine_grants.network_admin also writes a goat_revocations row of
-- kind portal.network_admin for the grant's custodian; granting it again
-- writes the reinstate first. While the ledger holds a custodian's
-- entitlement removed, its machine_grants row keeps network_admin 0, whoever
-- writes the row: another site's later row for the same grant (a quota change
-- made before it saw the removal) is applied with network_admin 0, and the
-- ledger row arriving from another site clears network_admin on the row
-- here, changing no other column. Both triggers are ENABLE ALWAYS, so they
-- run in Spock's apply as well as on this site's own writes.

ALTER TABLE goat_revocations DROP CONSTRAINT goat_revocations_kind_check;
ALTER TABLE goat_revocations ADD CONSTRAINT goat_revocations_kind_check CHECK (kind IN (
    'portal.api_key',        -- a vendor_api_keys row retired (rotation, rekey, collect)
    'portal.grant',          -- a grants row revoked
    'portal.network_admin'   -- a machine_grants custodian's network-admin entitlement removed
));

CREATE FUNCTION portal_network_admin_held_off() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.network_admin <> 0 AND goat_revoked('portal.network_admin', NEW.custodian) THEN
    NEW.network_admin := 0;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER machine_grants_network_admin_held_off BEFORE INSERT OR UPDATE ON machine_grants
  FOR EACH ROW EXECUTE FUNCTION portal_network_admin_held_off();
ALTER TABLE machine_grants ENABLE ALWAYS TRIGGER machine_grants_network_admin_held_off;

CREATE FUNCTION portal_network_admin_removed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.kind = 'portal.network_admin' AND NEW.action = 'revoke' THEN
    UPDATE machine_grants SET network_admin = 0
     WHERE custodian = NEW.subject_id AND network_admin <> 0;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER goat_revocations_network_admin_removed AFTER INSERT ON goat_revocations
  FOR EACH ROW EXECUTE FUNCTION portal_network_admin_removed();
ALTER TABLE goat_revocations ENABLE ALWAYS TRIGGER goat_revocations_network_admin_removed;

DO $$
DECLARE f text;
BEGIN
  FOREACH f IN ARRAY ARRAY['portal_network_admin_held_off()', 'portal_network_admin_removed()'] LOOP
    EXECUTE format('ALTER FUNCTION %s SET search_path = pg_catalog, %I, pg_temp', f, current_schema());
  END LOOP;
END $$;
