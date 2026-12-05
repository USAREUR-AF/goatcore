-- Registry schema version 21: the hub's resolution of an org prefix collision
-- (design island-mode-multi-writer.md §5.1, "Resolution queue"; inventory row
-- P2, class 4).
--
-- Two sites that register one prefix while cut off each keep their own org
-- row: the key is a random id and the prefix a unique index, so on heal each
-- site refuses the other's row (23505 on vendors_prefix_key) and
-- value_collisions lists the prefix. The hub keeps one org. Its directives
-- (spock-hub-directives, kinds vendor_delete and vendor_resave) have the
-- losing org's owner site remove that org's row here, then the kept org's
-- owner re-issue its row with portal_resave_vendor (version 5), so every site
-- receives it.
--
-- The losing row is removed with foreign-key actions off. Every table that
-- references an org by prefix (topics, envelopes, vendor_topic_activity,
-- vendor_progress) holds rows of the prefix, which the kept org takes over;
-- an ON DELETE CASCADE here would remove them, and the removal would replicate
-- to every site, the kept org's own rows included. The losing org's API keys
-- reference its id and authenticate for no other org: they are removed with
-- it, at every site.
--
-- Run by the hub's resolution tooling as a superuser; the portal itself never
-- calls it. Returns the number of rows removed, the org row included.

CREATE FUNCTION portal_delete_vendor_row(p_id text) RETURNS integer
LANGUAGE plpgsql AS $$
DECLARE n integer; k integer;
BEGIN
  SET LOCAL session_replication_role = replica;
  DELETE FROM vendors WHERE id = p_id;
  GET DIAGNOSTICS n = ROW_COUNT;
  IF n = 0 THEN
    RAISE EXCEPTION USING ERRCODE = 'P0002', MESSAGE = pg_catalog.format('org row %s is not here', p_id);
  END IF;
  DELETE FROM vendor_api_keys WHERE vendor_id = p_id;
  GET DIAGNOSTICS k = ROW_COUNT;
  RETURN n + k;
END $$;

DO $$
BEGIN
  EXECUTE pg_catalog.format('ALTER FUNCTION portal_delete_vendor_row(text) SET search_path = pg_catalog, %I, pg_temp', current_schema());
END $$;
