-- Schema version 15: a carriage pod's record and its generation number are
-- changed only at the site that owns the pod's slot (design
-- docs/design/island-mode-multi-writer.md §5.3, class 2; gate row I2,
-- inventory rows P47 and P48).
--
-- carriage_pods gets owner_site, set when a pod is registered here to this
-- site, which must own the pod's slot (portal_slot_owner_site, version 12: the
-- one range that holds the slot's index, otherwise the hub). A pod this
-- version finds, with owner_site empty, belongs to the owner of its slot. The
-- column is added with a constant default.
--
-- carriage_pods becomes a replicated table (registry.ReplicatedTables). What a
-- site saw of the pod's visits, its last pull (last_pulled_at,
-- last_pulled_generation) and ledger upload (last_ledger_at), is that site's
-- own (design §5.3, class L): the three columns move to carriage_pod_visits, a
-- table of this site's (registry.LocalTables), with the values they held. A
-- pull served at any site then writes nothing to the replicated row, so it
-- cannot carry an older generation over the owner's newer one.
--
-- At a portal with a site name, a site that does not own the pod is refused
-- (GP001, naming the owner; the portal answers 409 not_owner_site):
--   - a registration (INSERT) of a pod on another site's slot;
--   - any UPDATE or DELETE.
-- A new generation is an UPDATE of generation, content_hash and issued_at,
-- so it is numbered only at the owner; another site serves the stored number
-- when its rendering has the stored hash (IssueCarriageGeneration writes
-- nothing then). owner_site does not change on UPDATE.
--
-- The trigger is ordinary: it fires on this site's own writes and not inside
-- Spock's apply (session_replication_role = replica), so the owner's changes
-- reach every site unchanged. Every site reaches this version before the
-- registry joins a replication set (spock_mesh_schema_floor).

ALTER TABLE carriage_pods ADD COLUMN owner_site TEXT COLLATE "C" NOT NULL DEFAULT '';

CREATE TABLE carriage_pod_visits (
    pod_slot               TEXT COLLATE "C" PRIMARY KEY,
    last_pulled_at         BIGINT,   -- when this site last served the pod a generation
    last_pulled_generation BIGINT,   -- the generation it served then
    last_ledger_at         BIGINT    -- when the pod last posted its ledger here
);
INSERT INTO carriage_pod_visits (pod_slot, last_pulled_at, last_pulled_generation, last_ledger_at)
SELECT pod_slot, last_pulled_at, last_pulled_generation, last_ledger_at
  FROM carriage_pods
 WHERE last_pulled_at IS NOT NULL OR last_pulled_generation IS NOT NULL OR last_ledger_at IS NOT NULL;
ALTER TABLE carriage_pods DROP COLUMN last_pulled_at, DROP COLUMN last_pulled_generation, DROP COLUMN last_ledger_at;

-- The site that owns a pod: the owner it names, otherwise the owner of its
-- slot; NULL when none can be named.
CREATE FUNCTION portal_carriage_pod_owner(p_owner text, p_pod_slot text) RETURNS text
LANGUAGE sql STABLE AS $$
  SELECT coalesce(nullif(p_owner, ''),
                  portal_slot_owner_site((SELECT s.idx FROM slots s WHERE s.slot_id = p_pod_slot)))
$$;

CREATE FUNCTION portal_carriage_pod_refuse() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  v_site text := portal_site();
BEGIN
  IF v_site = '' THEN
    RETURN coalesce(NEW, OLD);
  END IF;
  IF TG_OP = 'INSERT' THEN
    IF NEW.owner_site <> '' AND NEW.owner_site <> v_site THEN
      RAISE EXCEPTION USING ERRCODE = 'GP001',
        MESSAGE = format('carriage pod %s is registered with this site as its owner, not site %s; this is site %s',
                         NEW.pod_slot, NEW.owner_site, v_site);
    END IF;
    PERFORM portal_require_record_owner(portal_carriage_pod_owner('', NEW.pod_slot),
                                        format('the slot of carriage pod %s', NEW.pod_slot));
    NEW.owner_site := v_site;
    RETURN NEW;
  END IF;
  IF TG_OP = 'UPDATE' THEN
    IF NEW.owner_site IS DISTINCT FROM OLD.owner_site THEN
      RAISE EXCEPTION USING ERRCODE = 'GP001',
        MESSAGE = format('carriage pod %s keeps its owner site (%s); this is site %s',
                         OLD.pod_slot, coalesce(portal_carriage_pod_owner(OLD.owner_site, OLD.pod_slot), 'none named'), v_site);
    END IF;
  END IF;
  PERFORM portal_require_record_owner(portal_carriage_pod_owner(OLD.owner_site, OLD.pod_slot),
                                      format('carriage pod %s', OLD.pod_slot));
  RETURN coalesce(NEW, OLD);
END $$;

CREATE TRIGGER carriage_pods_owner_refuse BEFORE INSERT OR UPDATE OR DELETE ON carriage_pods
  FOR EACH ROW EXECUTE FUNCTION portal_carriage_pod_refuse();

-- Each function above resolves every name through pg_catalog, the registry's
-- schema and then pg_temp, whatever search_path the caller has.
DO $$
DECLARE f text;
BEGIN
  FOREACH f IN ARRAY ARRAY['portal_carriage_pod_owner(text,text)', 'portal_carriage_pod_refuse()'] LOOP
    EXECUTE format('ALTER FUNCTION %s SET search_path = pg_catalog, %I, pg_temp', f, current_schema());
  END LOOP;
END $$;
