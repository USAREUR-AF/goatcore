-- Schema version 6: the goatnet's hub as the database server names it, and
-- slot ranges written only at the hub (design
-- docs/design/island-mode-multi-writer.md §9.7).
--
-- The hub is the server setting goat.hub_site, the hub's Spock node name,
-- which ory-narrow-repset writes cluster-wide from goatnet_hub_site. The
-- portal's GOAT_HUB_SITE (portal_site.hub, version 5) must equal it: the
-- portal refuses to start otherwise (Registry.RequireHub). goat.hub_epoch,
-- the value the operator makes new at every hub move, is read the way the
-- hub-owned column guard reads it; nothing in this version uses it yet.
--
-- slot_ranges decides which site owns a slot, so it is written only at the
-- hub: a local write at any other site is refused (GP001). Spock's apply runs
-- as a replica and fires no ordinary trigger, so the hub's rows still arrive
-- at every site. No two ranges overlap, whichever sites hold them: version 5's
-- trigger names the clash, and the exclusion constraint below also holds
-- between two writes made at once.
--
-- Every site reaches this version before the registry joins a replication set
-- (spock-mesh-peering refuses a join below spock_mesh_schema_floor).

CREATE FUNCTION portal_hub_site() RETURNS text
LANGUAGE sql STABLE AS $$
  SELECT nullif(current_setting('goat.hub_site', true), '')
$$;

-- The epoch counts only when it is at least 128 bits of hex (a uuid, or
-- `openssl rand -hex 16` or longer; dashes allowed); anything shorter is unset.
CREATE FUNCTION portal_hub_epoch() RETURNS text
LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN length(replace(e, '-', '')) >= 32 AND replace(e, '-', '') ~ '^[0-9a-fA-F]+$'
              THEN e END
    FROM (SELECT nullif(current_setting('goat.hub_epoch', true), '') AS e) s
$$;

CREATE FUNCTION portal_slot_ranges_hub_only() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  -- A portal at one site only (no site name) keeps writing its own ranges.
  IF portal_site() <> '' AND portal_site() IS DISTINCT FROM portal_hub_site() THEN
    RAISE EXCEPTION USING ERRCODE = 'GP001',
      MESSAGE = format('slot ranges are written only at the hub (%s); this portal is at %s',
                       coalesce(portal_hub_site(), 'goat.hub_site unset'), portal_site()),
      HINT = 'set PORTAL_SLOT_RANGES at the hub; every other site declares the same list and reads the rows the hub wrote';
  END IF;
  RETURN coalesce(NEW, OLD);
END $$;

CREATE TRIGGER slot_ranges_hub_only BEFORE INSERT OR UPDATE OR DELETE ON slot_ranges
  FOR EACH ROW EXECUTE FUNCTION portal_slot_ranges_hub_only();

-- Ranges written before version 5's trigger may already overlap (each portal
-- used to insert its own configuration). Name them and stop, rather than let
-- the constraint below fail with no hint of what to change.
DO $$
DECLARE
  clash text;
BEGIN
  SELECT string_agg(format('%s:%s-%s and %s:%s-%s', x.site, x.lo, x.hi, y.site, y.lo, y.hi), ', ')
    INTO clash
    FROM slot_ranges x JOIN slot_ranges y
      ON (x.site, x.lo) < (y.site, y.lo) AND x.lo <= y.hi AND y.lo <= x.hi;
  IF clash IS NOT NULL THEN
    RAISE EXCEPTION 'slot_ranges holds overlapping ranges (%): remove all but one of each at the hub, then start the portal again', clash;
  END IF;
END $$;

ALTER TABLE slot_ranges ADD CONSTRAINT slot_ranges_no_overlap
  EXCLUDE USING gist (int8range(lo, hi, '[]') WITH &&);
