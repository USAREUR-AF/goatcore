-- Schema version 14: an org's offboarding holds at every site (inventory row
-- P8; design island-mode-multi-writer.md §3.1 class 3, §5.2).
--
-- Offboarding deletes the org's row (DeleteVendor). A trigger on vendors,
-- firing on this site's own deletes only, appends a goat_revocations row of
-- kind portal.vendor for the org's prefix, after the row's delete and in its
-- transaction. At another site the org's row may meet a later edit there, and
-- the delete arriving does not remove it; the ledger row arriving after it
-- does: a trigger on goat_revocations, ENABLE ALWAYS so it runs in Spock's
-- apply as well as here, deletes the org with that prefix. That delete is a
-- trigger's own (pg_trigger_depth() > 1) and appends no second ledger row. A
-- prefix back in the pool can name a new org; each offboarding of it is a new
-- ledger row.

-- Every kind of the portal's ledger. The network-admin removal (P12) adds its
-- kind in its own migration with this same list, so either order of the two
-- leaves both.
ALTER TABLE goat_revocations DROP CONSTRAINT goat_revocations_kind_check;
ALTER TABLE goat_revocations ADD CONSTRAINT goat_revocations_kind_check CHECK (kind IN (
    'portal.api_key',        -- a vendor_api_keys row retired (rotation, rekey, collect)
    'portal.grant',          -- a grants row revoked
    'portal.network_admin',  -- a machine_grants custodian's network-admin entitlement removed
    'portal.vendor'          -- an org offboarded: its vendors row deleted
));

CREATE FUNCTION portal_vendor_offboarded() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF pg_trigger_depth() = 1 THEN
    PERFORM goat_revoke('portal.vendor', OLD.prefix);
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER vendors_offboarded AFTER DELETE ON vendors
  FOR EACH ROW EXECUTE FUNCTION portal_vendor_offboarded();

CREATE FUNCTION portal_vendor_removed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.kind = 'portal.vendor' AND NEW.action = 'revoke' THEN
    DELETE FROM vendors WHERE prefix = NEW.subject_id;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER goat_revocations_vendor_removed AFTER INSERT ON goat_revocations
  FOR EACH ROW EXECUTE FUNCTION portal_vendor_removed();
ALTER TABLE goat_revocations ENABLE ALWAYS TRIGGER goat_revocations_vendor_removed;

-- Each function above resolves every name through pg_catalog, the registry's
-- schema and then pg_temp, whatever search_path the caller has.
DO $$
DECLARE f text;
BEGIN
  FOREACH f IN ARRAY ARRAY['portal_vendor_offboarded()', 'portal_vendor_removed()'] LOOP
    EXECUTE format('ALTER FUNCTION %s SET search_path = pg_catalog, %I, pg_temp', f, current_schema());
  END LOOP;
END $$;
