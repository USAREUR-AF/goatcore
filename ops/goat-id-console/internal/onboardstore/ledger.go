package onboardstore

import (
	"context"
	"fmt"

	"github.com/jmoiron/sqlx"
)

// Revocation ledger kinds (design island-mode-multi-writer.md §3.1, class 3).
const (
	LedgerInvite      = "console.invite"
	LedgerOperatorKey = "console.operator_key"
)

// revocationLedgerSQL is migration version 5, applied only by a store opened
// with a site (design island-mode-multi-writer.md §3.1, class 3: a revocation
// is a ledger row). It adds goat_revocations, the ADR 1193 ledger in the
// shape the portal registry's has (its migration 0005), with the kinds
// console.invite and console.operator_key, and two views that read an
// invite's and an operator key's revocation from the ledger:
// onboard_invites_effective and operator_keys_effective.
//
// A subject is revoked while a revoke row for it is not named by a reinstate
// row; no timestamp enters that decision. A revoke row's id is derived from
// its kind and subject, so two sites revoking one subject while cut off write
// one row, which Spock resolves as insert_exists. The ledger is insert-only:
// an UPDATE is refused, except the one Spock's apply makes to that row (the
// session in replica mode, the id, kind, subject, action and cancels
// unchanged), and a DELETE is refused. The trigger fires ALWAYS, also for a
// change replication applies.
const revocationLedgerSQL = `
CREATE TABLE goat_revocations (
    id          uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    kind        text        COLLATE "C" NOT NULL CHECK (kind IN ('console.invite', 'console.operator_key')),
    subject_id  text        COLLATE "C" NOT NULL,
    action      text        COLLATE "C" NOT NULL CHECK (action IN ('revoke', 'reinstate')),
    at          timestamptz NOT NULL DEFAULT clock_timestamp(),
    actor       text        COLLATE "C" NOT NULL DEFAULT current_user,
    site        text        COLLATE "C" NOT NULL DEFAULT '',
    cancels     uuid[],
    CONSTRAINT goat_revocations_cancels_on_reinstate CHECK (action = 'reinstate' OR cancels IS NULL)
);
CREATE INDEX goat_revocations_subject ON goat_revocations (kind, subject_id);

CREATE FUNCTION goat_revocations_immutable() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE'
     AND current_setting('session_replication_role') = 'replica'
     AND (NEW.id, NEW.kind, NEW.subject_id, NEW.action, NEW.cancels)
         IS NOT DISTINCT FROM (OLD.id, OLD.kind, OLD.subject_id, OLD.action, OLD.cancels) THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION '% is insert-only: % refused', TG_TABLE_NAME, TG_OP;
END $$;
CREATE TRIGGER goat_revocations_immutable BEFORE UPDATE OR DELETE ON goat_revocations
  FOR EACH ROW EXECUTE FUNCTION goat_revocations_immutable();
ALTER TABLE goat_revocations ENABLE ALWAYS TRIGGER goat_revocations_immutable;

CREATE FUNCTION goat_revoked(p_kind text, p_subject text) RETURNS boolean
LANGUAGE sql STABLE AS $$
  SELECT EXISTS (
    SELECT 1 FROM goat_revocations r
     WHERE r.kind = p_kind AND r.subject_id = p_subject AND r.action = 'revoke'
       AND NOT EXISTS (
         SELECT 1 FROM goat_revocations c
          WHERE c.kind = p_kind AND c.subject_id = p_subject AND c.action = 'reinstate'
            AND r.id = ANY (c.cancels)))
$$;

CREATE FUNCTION goat_revoked_at(p_kind text, p_subject text) RETURNS bigint
LANGUAGE sql STABLE AS $$
  SELECT extract(epoch FROM min(r.at))::bigint FROM goat_revocations r
   WHERE r.kind = p_kind AND r.subject_id = p_subject AND r.action = 'revoke'
$$;

CREATE FUNCTION goat_revoked_by(p_kind text, p_subject text) RETURNS text
LANGUAGE sql STABLE AS $$
  SELECT r.actor FROM goat_revocations r
   WHERE r.kind = p_kind AND r.subject_id = p_subject AND r.action = 'revoke'
   ORDER BY r.at, r.id LIMIT 1
$$;

-- The invites and operator keys as every reader sees them: a subject with a
-- revoke in the ledger is revoked, and a revoked key holds no secret. Every
-- other column is the table's, in its order.
DO $$
DECLARE
  cols text;
BEGIN
  SELECT string_agg(CASE a.attname
           WHEN 'status' THEN 'CASE WHEN goat_revoked(''console.invite'', i.id) THEN ''revoked''::text COLLATE "C" ELSE i.status END AS status'
           WHEN 'revoked_at' THEN 'CASE WHEN goat_revoked(''console.invite'', i.id) THEN coalesce(i.revoked_at, goat_revoked_at(''console.invite'', i.id)) ELSE i.revoked_at END AS revoked_at'
           ELSE format('i.%I', a.attname) END, ', ' ORDER BY a.attnum)
    INTO cols
    FROM pg_attribute a
   WHERE a.attrelid = 'onboard_invites'::regclass AND a.attnum > 0 AND NOT a.attisdropped;
  EXECUTE 'CREATE VIEW onboard_invites_effective AS SELECT ' || cols || ' FROM onboard_invites i';

  SELECT string_agg(CASE a.attname
           WHEN 'status' THEN 'CASE WHEN goat_revoked(''console.operator_key'', k.id) THEN ''revoked''::text COLLATE "C" ELSE k.status END AS status'
           WHEN 'secret' THEN 'CASE WHEN goat_revoked(''console.operator_key'', k.id) THEN ''''::text COLLATE "C" ELSE k.secret END AS secret'
           WHEN 'revoked_at' THEN 'CASE WHEN goat_revoked(''console.operator_key'', k.id) AND k.revoked_at = 0 THEN coalesce(goat_revoked_at(''console.operator_key'', k.id), 0) ELSE k.revoked_at END AS revoked_at'
           WHEN 'revoked_by' THEN 'CASE WHEN goat_revoked(''console.operator_key'', k.id) AND k.revoked_by = '''' THEN coalesce(goat_revoked_by(''console.operator_key'', k.id), '''')::text COLLATE "C" ELSE k.revoked_by END AS revoked_by'
           ELSE format('k.%I', a.attname) END, ', ' ORDER BY a.attnum)
    INTO cols
    FROM pg_attribute a
   WHERE a.attrelid = 'operator_keys'::regclass AND a.attnum > 0 AND NOT a.attisdropped;
  EXECUTE 'CREATE VIEW operator_keys_effective AS SELECT ' || cols || ' FROM operator_keys k';
END $$;
`

// hasLedger reports whether this store records revocations in
// goat_revocations: a store opened with a site, at version 5.
func (s *Store) hasLedger() bool { return !s.site.SingleSite() }

// invitesFrom and operatorKeysFrom name the relation a read takes invites and
// operator keys from, aliased to the table's name so a query's column
// references are the same either way.
func (s *Store) invitesFrom() string {
	if s.hasLedger() {
		return "onboard_invites_effective AS onboard_invites"
	}
	return "onboard_invites"
}

func (s *Store) operatorKeysFrom() string {
	return s.operatorKeysView() + " AS operator_keys"
}

// operatorKeysView is the relation itself, for a query that gives it an
// alias of its own.
func (s *Store) operatorKeysView() string {
	if s.hasLedger() {
		return "operator_keys_effective"
	}
	return "operator_keys"
}

// writeRevocation records one revoke of a subject in the ledger. The row's id
// is derived from the kind and the subject, so a second revoke, here or at
// another site, is the same row.
func (s *Store) writeRevocation(ctx context.Context, tx *sqlx.Tx, kind, subject, actor string) error {
	if actor == "" {
		actor = "console"
	}
	if _, err := tx.ExecContext(ctx, `
		INSERT INTO goat_revocations (id, kind, subject_id, action, actor, site)
		VALUES (md5($1::text || ':' || $2::text || ':revoke')::uuid, $1, $2, 'revoke', $3, $4)
		ON CONFLICT (id) DO NOTHING`, kind, subject, actor, s.site.Site); err != nil {
		return fmt.Errorf("record %s revocation: %w", kind, err)
	}
	return nil
}

// revoked reports whether the ledger holds a revoke of the subject; false for
// a store with no ledger.
func (s *Store) revoked(ctx context.Context, q sqlx.QueryerContext, kind, subject string) (bool, error) {
	if !s.hasLedger() {
		return false, nil
	}
	var r bool
	if err := sqlx.GetContext(ctx, q, &r, `SELECT goat_revoked($1, $2)`, kind, subject); err != nil {
		return false, fmt.Errorf("read %s revocation: %w", kind, err)
	}
	return r, nil
}
