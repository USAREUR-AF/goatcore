-- Schema version 14: a pod's local rules (carriage_local_rules) take a multi-writer
-- class (design island-mode-multi-writer.md §5.3; inventory rows P59, P60).
--
-- Class 1. A local rule recorded with no id takes one derived from the pod's slot
-- and the ledger line's seq, so a line the pod sent to two sites is one row. A
-- different line at one seq is a unique violation, which Spock logs and
-- value_collisions lists. An existing row keeps its random id.
--
-- Class 2. Ratifying or letting a line lapse is an insert-only row of
-- carriage_local_rule_decisions, one per line, made at the site that owns the
-- pod's slot (portal_slot_owner_site(), schema version 12) through
-- portal_decide_local_rule; a lapse the portal records when the line arrives is
-- written where it arrived. A second decision for one line is refused at a site
-- that holds the first (GP002), and is a unique violation when two sites made
-- them while cut off. The decision columns leave carriage_local_rules: a line's
-- state is read from carriage_local_rules_effective.

-- ---------------------------------------------------------------- class 1: derived ids
CREATE FUNCTION portal_local_rule_id(p_pod_slot text, p_seq bigint) RETURNS text
LANGUAGE sql IMMUTABLE STRICT AS $$
  SELECT 'lr_' || substr(md5('local_rule' || chr(31) || p_pod_slot || chr(31) || p_seq::text), 1, 16)
$$;

CREATE FUNCTION portal_local_rule_derive_id() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.id IS NULL THEN
    NEW.id := portal_local_rule_id(NEW.pod_slot, NEW.seq);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER carriage_local_rules_derive_id BEFORE INSERT ON carriage_local_rules
  FOR EACH ROW EXECUTE FUNCTION portal_local_rule_derive_id();

-- ---------------------------------------------------------------- class 2: decisions
CREATE TABLE carriage_local_rule_decisions (
    local_rule_id    TEXT COLLATE "C" PRIMARY KEY,  -- carriage_local_rules.id
    state            TEXT COLLATE "C" NOT NULL CHECK (state IN ('ratified', 'lapsed')),
    note             TEXT NOT NULL DEFAULT '',
    decided_at       BIGINT NOT NULL,
    decided_by       TEXT COLLATE "C" NOT NULL,
    ratified_rule_id TEXT COLLATE "C"
);

INSERT INTO carriage_local_rule_decisions (local_rule_id, state, note, decided_at, decided_by, ratified_rule_id)
SELECT id, state, state_note, coalesce(decided_at, received_at), coalesce(decided_by, 'portal'), ratified_rule_id
  FROM carriage_local_rules
 WHERE state <> 'pending';

DROP INDEX IF EXISTS carriage_local_rules_state_idx;
ALTER TABLE carriage_local_rules
  DROP COLUMN state,
  DROP COLUMN state_note,
  DROP COLUMN decided_at,
  DROP COLUMN decided_by,
  DROP COLUMN ratified_rule_id;

-- A line with its decision, or pending while it has none.
CREATE VIEW carriage_local_rules_effective AS
SELECT l.id, l.pod_slot, l.seq, l.entry, l.action, l.pod_rule_id, l.source_slot, l.until, l.reason,
       l.authority_identity, l.authority_cn, l.entry_ts,
       coalesce(d.state, 'pending')::text COLLATE "C" AS state,
       coalesce(d.note, '')::text AS state_note,
       l.received_at, d.decided_at, d.decided_by, d.ratified_rule_id
  FROM carriage_local_rules l
  LEFT JOIN carriage_local_rule_decisions d ON d.local_rule_id = l.id;

-- Refuse (GP001) a decision on a line of a pod whose slot another site owns. A
-- portal with no site name has one writer and refuses none.
CREATE FUNCTION portal_require_local_rule_owner(p_id text) RETURNS void
LANGUAGE plpgsql STABLE AS $$
DECLARE v_pod text; v_idx bigint;
BEGIN
  SELECT pod_slot INTO v_pod FROM carriage_local_rules WHERE id = p_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION USING ERRCODE = 'P0002', MESSAGE = format('local rule %s not found', p_id);
  END IF;
  IF portal_site() = '' THEN
    RETURN;
  END IF;
  SELECT idx INTO v_idx FROM slots WHERE slot_id = v_pod;
  PERFORM portal_require_slot_owner_site(v_idx, v_pod, format('a decision on local rule %s', p_id));
END $$;

-- Ratify or let lapse a line at p_at: at the pod's owner site only, once. Raises P0002
-- for an unknown line, GP001 at another site, GP002 when already decided.
CREATE FUNCTION portal_decide_local_rule(p_id text, p_state text, p_note text, p_by text, p_ratified_rule_id text,
                                         p_at bigint)
RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  PERFORM portal_require_local_rule_owner(p_id);
  BEGIN
    INSERT INTO carriage_local_rule_decisions (local_rule_id, state, note, decided_at, decided_by, ratified_rule_id)
    VALUES (p_id, p_state, coalesce(p_note, ''), p_at, p_by, nullif(p_ratified_rule_id, ''));
  EXCEPTION WHEN unique_violation THEN
    RAISE EXCEPTION USING ERRCODE = 'GP002', MESSAGE = format('local rule %s is already decided', p_id);
  END;
END $$;

-- Each function above resolves every name through pg_catalog, the registry's
-- schema and then pg_temp, whatever search_path the caller has.
DO $$
DECLARE f text;
BEGIN
  FOREACH f IN ARRAY ARRAY[
    'portal_local_rule_id(text,bigint)',
    'portal_local_rule_derive_id()',
    'portal_require_local_rule_owner(text)',
    'portal_decide_local_rule(text,text,text,text,text,bigint)'
  ] LOOP
    EXECUTE format('ALTER FUNCTION %s SET search_path = pg_catalog, %I, pg_temp', f, current_schema());
  END LOOP;
END $$;
