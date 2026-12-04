-- Schema version 12: the store refuses a write to a slot at a site that does
-- not own it, and a machine affiliation repair away from the hub (gate row I6;
-- design island-mode-write-inventory.md §11, inventory rows P1, P13, P14,
-- P16).
--
-- The site is this site's stored row (portal_site()), a slot's owner the
-- stored slot ranges (portal_slot_owner()), and the hub the installer's record
-- (portal_hub_site(), schema version 11). No session, database or role
-- setting is read. A portal with no site name is one writer, as before.
--
-- The triggers are ordinary: they fire on this site's own writes and not
-- inside Spock's apply (session_replication_role = replica), so the owner's
-- changes reach every site unchanged.

-- REFUSE at a site that does not own the slot: a new assignment of a slot
-- outside this site's range (a claim), and, within one assignment, a change
-- of the slot's identity or its lifecycle class.
CREATE FUNCTION portal_slot_owner_refuse() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE v_owner text;
BEGIN
  IF portal_site() = '' THEN
    RETURN NEW;  -- a portal at one site only: one writer, as before
  END IF;
  IF NEW.assignment_id IS DISTINCT FROM OLD.assignment_id THEN
    IF NEW.assignment_id IS NOT NULL AND NOT portal_slot_claimable(OLD.idx) THEN
      v_owner := nullif(portal_slot_owner(OLD.idx), '');
      RAISE EXCEPTION USING ERRCODE = 'GP001',
        MESSAGE = format('slot %s is claimed only at the site whose range holds it (%s), and this is site %s',
                         OLD.slot_id, coalesce(v_owner, 'no single range'), portal_site()),
        HINT    = 'claim a slot of this site''s own range';
    END IF;
    RETURN NEW;
  END IF;
  IF (NEW.identity_id, NEW.lifecycle_class) IS DISTINCT FROM (OLD.identity_id, OLD.lifecycle_class) THEN
    PERFORM portal_require_owner(portal_slot_owner(OLD.idx), format('slot %s', OLD.slot_id));
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER slots_owner_refuse BEFORE UPDATE ON slots
  FOR EACH ROW EXECUTE FUNCTION portal_slot_owner_refuse();

-- A machine grant's affiliation, repaired: at the hub only (inventory row
-- P13; the slots' half is portal_restamp_affiliation). Returns the rows
-- changed, 0 when the grant no longer holds p_from.
CREATE FUNCTION portal_repair_grant_affiliation(p_custodian text, p_from text, p_to text)
RETURNS integer
LANGUAGE plpgsql AS $$
DECLARE n integer;
BEGIN
  IF NOT portal_at_hub() THEN
    RAISE EXCEPTION USING ERRCODE = 'GP001',
      MESSAGE = format('a machine grant''s affiliation is repaired only at the hub (%s); this portal is at %s',
                       coalesce(portal_hub_site(), 'no hub recorded'), portal_site()),
      HINT    = 'run the repair at the hub; while it is cut off, it waits until the link returns';
  END IF;
  UPDATE machine_grants SET affiliation = p_to WHERE custodian = p_custodian AND affiliation = p_from;
  GET DIAGNOSTICS n = ROW_COUNT;
  RETURN n;
END $$;
