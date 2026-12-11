-- Schema version 30: a slot's claim records the site that made it
-- (docs/design/phoenix-provenance.md §5). A slot is claimed only at the site
-- whose range holds it (version 12), but the ranges come from configuration
-- and can be cut again, so the slot's owner today may not be the site that
-- claimed it. slots.claimed_site keeps that site.
--
-- The column is part of the claim (design island-mode-multi-writer.md §3.1
-- class 2), and follows the assignment:
--   CLAIM  a write that gives the slot a holder (assigned_to set or changed,
--          revoked_at cleared, or a new assignment_id, as version 12 counts a
--          claim) sets it to this site, portal_site(); a portal with no site
--          name (a one-site goatnet) records '';
--   FREE   a write that empties assigned_to empties it;
--   ELSE   it does not change. A reissue, a hand-over or an enrolment keeps
--          the assignment, and so the site that claimed it.
-- On this site's own writes slots_claimed_site stamps it, so a claim made
-- outside allocateSlot records it too, and refuses (GP001) a value that names
-- another site or a change outside a claim or a free. At another site's
-- apply (portal_slot_apply, as version 25 with the column added) a free from
-- any site empties it, as version 12 lets any site free a slot; any other
-- change from a site that does not own the slot keeps this site's value, an owner's
-- value naming a site other than the sender is kept out, and an unassigned
-- row from any site is taken only with no claiming site; each is recorded in
-- portal_apply_refused.
--
-- Slots claimed before this version keep '': the claim's site was not
-- recorded. No row is rewritten: the column is added with a constant default.
-- A row that carries the column cannot be applied at a site whose table lacks
-- it, so every site reaches this version before the registry joins a
-- replication set (spock_mesh_schema_floor).

ALTER TABLE slots ADD COLUMN claimed_site TEXT COLLATE "C" NOT NULL DEFAULT '';

CREATE FUNCTION portal_slot_claimed_site() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  v_claim boolean;
  v_free  boolean;
BEGIN
  IF TG_OP = 'INSERT' THEN
    v_claim := NEW.assigned_to IS NOT NULL;
    v_free  := NOT v_claim;
    IF NEW.claimed_site <> '' AND (v_free OR NEW.claimed_site IS DISTINCT FROM portal_site()) THEN
      RAISE EXCEPTION USING ERRCODE = 'GP001',
        MESSAGE = format('slot %s: claimed_site %s is written only by a claim, as this site (%s)',
                         NEW.slot_id, NEW.claimed_site, portal_site());
    END IF;
  ELSE
    v_claim := NEW.assigned_to IS NOT NULL
               AND (NEW.assigned_to IS DISTINCT FROM OLD.assigned_to OR OLD.revoked_at IS NOT NULL
                    OR NEW.assignment_id IS DISTINCT FROM OLD.assignment_id);
    v_free  := NEW.assigned_to IS NULL AND OLD.assigned_to IS NOT NULL;
    IF NEW.claimed_site IS DISTINCT FROM OLD.claimed_site
       AND NOT (v_claim AND NEW.claimed_site = portal_site())
       AND NOT (v_free AND NEW.claimed_site = '') THEN
      RAISE EXCEPTION USING ERRCODE = 'GP001',
        MESSAGE = format('slot %s: claimed_site changes only with a claim, to this site (%s), or with a free, to empty; not to %s',
                         OLD.slot_id, portal_site(), coalesce(nullif(NEW.claimed_site, ''), 'empty')),
        HINT    = 'claim the slot (allocateSlot) or free it (RevokeSlot)';
    END IF;
  END IF;
  IF v_claim THEN
    NEW.claimed_site := portal_site();
  ELSIF v_free THEN
    NEW.claimed_site := '';
  END IF;
  RETURN NEW;
END $$;
-- Ordinary: it fires on this site's own writes, not inside Spock's apply
-- (session_replication_role = replica), where portal_slot_apply decides.
CREATE TRIGGER slots_claimed_site BEFORE INSERT OR UPDATE ON slots
  FOR EACH ROW EXECUTE FUNCTION portal_slot_claimed_site();

CREATE OR REPLACE FUNCTION portal_slot_apply() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  v_sender   text;
  v_reason   text;
  v_owner    boolean;
  v_refused  boolean := false;
  v_received jsonb;
  v_restamped boolean := false;
BEGIN
  IF current_setting('session_replication_role') <> 'replica' OR portal_apply_site() = '' THEN
    RETURN coalesce(NEW, OLD);  -- this site's own write: versions 10 and 12 check it
  END IF;
  v_sender := portal_sending_node();
  IF v_sender IS NULL THEN
    RETURN coalesce(NEW, OLD);  -- a superuser's own session in replica mode, not an apply
  END IF;
  v_reason := portal_apply_distrust(v_sender);

  IF TG_OP = 'DELETE' THEN
    IF v_reason IS NULL AND portal_node_is_site(v_sender, portal_slot_owner_site(OLD.idx)) THEN
      RETURN OLD;
    END IF;
    PERFORM portal_apply_refuse(TG_TABLE_NAME, OLD.slot_id, TG_OP, v_sender, coalesce(v_reason, 'not_owner'), to_jsonb(OLD));
    RETURN NULL;
  END IF;

  IF TG_OP = 'INSERT' THEN
    IF (NEW.assigned_to IS NULL AND NEW.assignment_id IS NULL AND NEW.identity_id IS NULL
        AND NEW.lifecycle_class = '' AND NEW.claimed_site = ''
        AND (NEW.enrolled_by, NEW.node_class, NEW.autonomy, NEW.affiliation, NEW.workloads, NEW.enrolled_at)
            IS NOT DISTINCT FROM (NULL::text, NULL::text, NULL::text, NULL::text, NULL::text, NULL::bigint))
       OR (v_reason IS NULL AND portal_node_is_site(v_sender, portal_slot_owner_site(NEW.idx))
           AND (NEW.claimed_site = '' OR portal_node_is_site(v_sender, NEW.claimed_site))) THEN
      RETURN NEW;
    END IF;
    PERFORM portal_apply_refuse(TG_TABLE_NAME, NEW.slot_id, TG_OP, v_sender, coalesce(v_reason, 'not_owner'), to_jsonb(NEW));
    RETURN NULL;
  END IF;

  v_received := to_jsonb(NEW);
  v_owner := v_reason IS NULL AND portal_node_is_site(v_sender, portal_slot_owner_site(OLD.idx));
  IF (NEW.idx, NEW.slot_id) IS DISTINCT FROM (OLD.idx, OLD.slot_id) THEN
    NEW.idx := OLD.idx;
    NEW.slot_id := OLD.slot_id;
    v_refused := true;
  END IF;
  IF NOT v_owner THEN
    IF NEW.assigned_to IS NOT NULL AND NEW.assigned_to IS DISTINCT FROM OLD.assigned_to THEN
      NEW.assigned_to := OLD.assigned_to;  -- clearing it removes authority; a holder is the owner's to name
      v_refused := true;
    END IF;
    IF (NEW.assignment_id, NEW.identity_id, NEW.lifecycle_class)
       IS DISTINCT FROM (OLD.assignment_id, OLD.identity_id, OLD.lifecycle_class) THEN
      NEW.assignment_id   := OLD.assignment_id;
      NEW.identity_id     := OLD.identity_id;
      NEW.lifecycle_class := OLD.lifecycle_class;
      v_refused := true;
    END IF;
    -- Version 30: any site may free a slot (version 12), and a free empties
    -- the claiming site with assigned_to; any other change of it is the owner's.
    IF NEW.claimed_site IS DISTINCT FROM OLD.claimed_site
       AND NOT (NEW.assigned_to IS NULL AND NEW.claimed_site = '') THEN
      NEW.claimed_site := OLD.claimed_site;
      v_refused := true;
    END IF;
    IF NEW.revoked_at IS DISTINCT FROM OLD.revoked_at AND NOT (OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL) THEN
      NEW.revoked_at := OLD.revoked_at;  -- revoking removes authority; anything else is the owner's
      v_refused := true;
    END IF;
    IF (NEW.enrolled_by, NEW.node_class, NEW.autonomy, NEW.affiliation, NEW.workloads, NEW.enrolled_at)
       IS DISTINCT FROM (OLD.enrolled_by, OLD.node_class, OLD.autonomy, OLD.affiliation, OLD.workloads, OLD.enrolled_at)
       AND NOT (NEW.enrolled_by IS NULL
                AND (NEW.node_class, NEW.autonomy, NEW.affiliation, NEW.workloads, NEW.enrolled_at)
                    IS NOT DISTINCT FROM (OLD.node_class, OLD.autonomy, OLD.affiliation, OLD.workloads, OLD.enrolled_at))
       AND NOT (v_reason IS NULL AND portal_node_is_site(v_sender, portal_hub_site())
                AND (OLD.assigned_to IS NULL OR OLD.revoked_at IS NOT NULL
                     OR EXISTS (SELECT 1 FROM portal_slot_restamps
                                 WHERE slot_id = OLD.slot_id AND assignment_id IS NOT DISTINCT FROM OLD.assignment_id))) THEN
      NEW.enrolled_by := OLD.enrolled_by;
      NEW.node_class  := OLD.node_class;
      NEW.autonomy    := OLD.autonomy;
      NEW.affiliation := OLD.affiliation;
      NEW.workloads   := OLD.workloads;
      NEW.enrolled_at := OLD.enrolled_at;
      v_refused := true;
    END IF;
  END IF;
  -- Version 30: the owner names only itself as the site that claimed the
  -- slot, or no site.
  IF v_owner AND NEW.claimed_site IS DISTINCT FROM OLD.claimed_site
     AND NEW.claimed_site <> '' AND NOT portal_node_is_site(v_sender, NEW.claimed_site) THEN
    NEW.claimed_site := OLD.claimed_site;
    v_refused := true;
  END IF;
  -- Version 25: within one assignment the hub's re-stamp overrides the owner
  -- (version 10). An owner's change of the record in an assignment this site
  -- holds a re-stamp for was made before the owner saw it (the owner's own
  -- enrolment is refused once it has, GP004), so the record keeps this
  -- site's values. A change that comes with a new assignment starts a new
  -- record, and a custody end only removes authority: both apply. An owner
  -- that is itself the hub (by the sending node against this site's hub
  -- record) made the re-stamp: its change is the re-stamp's own record, an
  -- affiliation repair or a custodian-anchor stamp, and applies.
  IF v_owner
     AND NOT portal_node_is_site(v_sender, portal_hub_site())
     AND NEW.assignment_id IS NOT DISTINCT FROM OLD.assignment_id
     AND (NEW.enrolled_by, NEW.node_class, NEW.autonomy, NEW.affiliation, NEW.workloads, NEW.enrolled_at)
         IS DISTINCT FROM (OLD.enrolled_by, OLD.node_class, OLD.autonomy, OLD.affiliation, OLD.workloads, OLD.enrolled_at)
     AND NOT (NEW.enrolled_by IS NULL
              AND (NEW.node_class, NEW.autonomy, NEW.affiliation, NEW.workloads, NEW.enrolled_at)
                  IS NOT DISTINCT FROM (OLD.node_class, OLD.autonomy, OLD.affiliation, OLD.workloads, OLD.enrolled_at))
     AND EXISTS (SELECT 1 FROM portal_slot_restamps
                  WHERE slot_id = OLD.slot_id AND assignment_id IS NOT DISTINCT FROM OLD.assignment_id) THEN
    NEW.enrolled_by := OLD.enrolled_by;
    NEW.node_class  := OLD.node_class;
    NEW.autonomy    := OLD.autonomy;
    NEW.affiliation := OLD.affiliation;
    NEW.workloads   := OLD.workloads;
    NEW.enrolled_at := OLD.enrolled_at;
    v_restamped := true;
  END IF;
  IF v_restamped AND NOT v_refused THEN
    PERFORM portal_apply_refuse(TG_TABLE_NAME, OLD.slot_id, TG_OP, v_sender, 'restamped', v_received);
  ELSIF v_refused THEN
    PERFORM portal_apply_refuse(TG_TABLE_NAME, OLD.slot_id, TG_OP, v_sender, coalesce(v_reason, 'not_owner'), v_received);
  END IF;
  RETURN NEW;
END $$;

DO $$
DECLARE f text;
BEGIN
  FOREACH f IN ARRAY ARRAY['portal_slot_claimed_site()', 'portal_slot_apply()'] LOOP
    EXECUTE format('ALTER FUNCTION %s SET search_path = pg_catalog, %I, pg_temp', f, current_schema());
  END LOOP;
END $$;
