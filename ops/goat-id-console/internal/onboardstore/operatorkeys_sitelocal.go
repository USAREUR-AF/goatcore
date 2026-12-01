package onboardstore

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"strings"
	"time"
)

// Operator keys under replication (docs/design/island-mode-multi-writer.md
// §3.2 and §3.3; write inventory C27 to C29).
//
// Schema version 4, applied with the owner_site versions (a console with a
// site), makes three changes to operator keys:
//
//   - The secret is held only at the site that approved it, in
//     operator_key_secrets, until its one collection. That table is not one of
//     Tables, so it joins no replication set; operator_keys.secret stays empty,
//     and a CHECK refuses any value there. operator_keys.verifier, the sha256
//     of the key in hex, replicates, and every site's key directory holds that
//     verifier (opkeys), which the portal accepts in place of the key.
//   - operator_keys.status is an absorbing rank, requested < active <
//     rejected < revoked, and a change may only move it up. An operator key is
//     never reinstated: a new key is a new row. The trigger
//     operator_keys_status_rank refuses a downward change with an error when
//     it is a local write, and at apply (a change replicated from another
//     site) drops it and records it in operator_key_refused, also site-local,
//     with the outcome 'refused': honest concurrency across a cut produces
//     such a change, so it is not a forgery.
//   - The site that refused a change writes its own row again as a local
//     change (ReassertRefusedOperatorKeys, run by the reconciler), so the
//     sending site, which kept its own later write over this site's earlier
//     one under whole-row last-write-wins, receives the higher status as the
//     later write and applies it. A concurrent approve and revoke therefore
//     end revoked at both sites, and a concurrent approve and reject end
//     rejected. The losing site's secret stays at that site until its
//     reconciler removes the key file and deletes the secret
//     (PurgeTerminalOperatorKeySecrets) once the row is terminal there.
//
// Which form a store uses is decided by its schema version, not by the site
// setting: a console with no site opened on a version 4 store (a goatnet back
// to one site) also keeps the secret at the site.
const operatorKeysSiteLocalSQL = `
CREATE TABLE IF NOT EXISTS operator_key_secrets (
  id         TEXT COLLATE "C" PRIMARY KEY,
  secret     TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL
);
ALTER TABLE operator_keys ADD COLUMN IF NOT EXISTS verifier TEXT COLLATE "C" NOT NULL DEFAULT '';
INSERT INTO operator_key_secrets (id, secret, created_at)
  SELECT id, secret, decided_at FROM operator_keys
   WHERE status = 'active' AND delivered_at = 0 AND secret <> ''
  ON CONFLICT (id) DO NOTHING;
UPDATE operator_keys SET verifier = encode(sha256(convert_to(secret, 'UTF8')), 'hex')
 WHERE status = 'active' AND delivered_at = 0 AND secret <> '' AND verifier = '';
UPDATE operator_keys SET secret = '' WHERE secret <> '';
ALTER TABLE operator_keys ADD CONSTRAINT operator_keys_secret_site_local CHECK (secret = '');

CREATE TABLE IF NOT EXISTS operator_key_refused (
  id              BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  at              TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
  key_id          TEXT COLLATE "C" NOT NULL,
  status_had      TEXT COLLATE "C" NOT NULL,
  status_received TEXT COLLATE "C" NOT NULL,
  outcome         TEXT COLLATE "C" NOT NULL DEFAULT 'refused' CHECK (outcome = 'refused'),
  applied_by      TEXT COLLATE "C" NOT NULL DEFAULT '',
  reasserted_at   TIMESTAMPTZ
);

CREATE OR REPLACE FUNCTION operator_key_status_rank(status TEXT) RETURNS INTEGER
LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE status WHEN 'requested' THEN 1 WHEN 'active' THEN 2
                     WHEN 'rejected' THEN 3 WHEN 'revoked' THEN 4 END
$$;

CREATE OR REPLACE FUNCTION operator_keys_status_rank() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
DECLARE
  had INTEGER := operator_key_status_rank(OLD.status);
  got INTEGER := operator_key_status_rank(NEW.status);
BEGIN
  IF got IS NOT NULL AND (had IS NULL OR got >= had) THEN
    RETURN NEW;
  END IF;
  IF pg_replication_origin_session_is_setup() THEN
    INSERT INTO operator_key_refused (key_id, status_had, status_received, applied_by)
      VALUES (OLD.id, OLD.status, NEW.status,
              coalesce((SELECT backend_type FROM pg_stat_activity WHERE pid = pg_backend_pid()), ''));
    RETURN NULL;
  END IF;
  RAISE EXCEPTION 'operator key %: status % cannot change to %: an operator key''s status only moves requested, active, rejected, revoked, and a revoked or rejected key is never reinstated (request a new one)',
    OLD.id, OLD.status, NEW.status USING ERRCODE = 'check_violation';
END $$;

-- Every UPDATE, not UPDATE OF status: Spock's apply names no updated columns,
-- so a column trigger would not fire for a change from another site.
DROP TRIGGER IF EXISTS operator_keys_status_rank ON operator_keys;
CREATE TRIGGER operator_keys_status_rank BEFORE UPDATE ON operator_keys
  FOR EACH ROW EXECUTE FUNCTION operator_keys_status_rank();
ALTER TABLE operator_keys ENABLE ALWAYS TRIGGER operator_keys_status_rank;
`

// operatorKeySecretExpr and operatorKeyVerifierExpr are the SELECT expressions
// for a key's secret and verifier in the store's form: at version 4 the secret
// is read from the site-local table.
func (s *Store) operatorKeySecretExpr() string {
	if s.keysLocal {
		return `COALESCE((SELECT ks.secret FROM operator_key_secrets ks WHERE ks.id = operator_keys.id), '')`
	}
	return `operator_keys.secret`
}

func (s *Store) operatorKeyVerifierExpr() string {
	if s.keysLocal {
		return `operator_keys.verifier`
	}
	return `''`
}

// LocalOperatorKeySecrets reports whether the store holds operator-key
// secrets only at the site (schema version 4): approvals write the verifier
// on the row and the reconciler writes key files at every site.
func (s *Store) LocalOperatorKeySecrets() bool { return s.keysLocal }

// ReassertRefusedOperatorKeys writes again, as a local change, every operator
// key whose replicated change this site refused at apply and has not yet
// written again, and returns how many keys it wrote. The row's values are
// unchanged; the write is what carries this site's higher status to the site
// that sent the lower one. A store before version 4 has no refusals: 0.
func (s *Store) ReassertRefusedOperatorKeys(ctx context.Context) (int, error) {
	if !s.keysLocal {
		return 0, nil
	}
	tx, err := s.db.BeginTxx(ctx, nil)
	if err != nil {
		return 0, fmt.Errorf("reassert refused operator keys: begin: %w", err)
	}
	defer func() { _ = tx.Rollback() }()
	var refusals []struct {
		ID    int64  `db:"id"`
		KeyID string `db:"key_id"`
	}
	if err := tx.SelectContext(ctx, &refusals, `SELECT id, key_id FROM operator_key_refused
		WHERE reasserted_at IS NULL ORDER BY id FOR UPDATE SKIP LOCKED`); err != nil {
		return 0, fmt.Errorf("reassert refused operator keys: %w", err)
	}
	keys := map[string]bool{}
	ids := make([]int64, 0, len(refusals))
	for _, r := range refusals {
		ids = append(ids, r.ID)
		if keys[r.KeyID] {
			continue
		}
		keys[r.KeyID] = true
		if _, err := tx.ExecContext(ctx, `UPDATE operator_keys SET status = status WHERE id = $1`, r.KeyID); err != nil {
			return 0, fmt.Errorf("reassert operator key %s: %w", r.KeyID, err)
		}
	}
	if len(ids) == 0 {
		return 0, nil
	}
	if _, err := tx.ExecContext(ctx, `UPDATE operator_key_refused SET reasserted_at = clock_timestamp() WHERE id = ANY($1)`, ids); err != nil {
		return 0, fmt.Errorf("reassert refused operator keys: mark: %w", err)
	}
	if err := tx.Commit(); err != nil {
		return 0, fmt.Errorf("reassert refused operator keys: commit: %w", err)
	}
	return len(keys), nil
}

// PurgeTerminalOperatorKeySecrets deletes the site-local secret of every key
// whose row is now rejected or revoked here, and returns how many. A revoke
// made at this site deletes its own; this removes the secret a site minted for
// an approval that lost, across a cut, to a reject or revoke made elsewhere.
func (s *Store) PurgeTerminalOperatorKeySecrets(ctx context.Context) (int, error) {
	if !s.keysLocal {
		return 0, nil
	}
	res, err := s.db.ExecContext(ctx, `DELETE FROM operator_key_secrets ks USING operator_keys k
		WHERE k.id = ks.id AND k.status IN ($1, $2)`, OperatorKeyRejected, OperatorKeyRevoked)
	if err != nil {
		return 0, fmt.Errorf("purge terminal operator key secrets: %w", err)
	}
	n, err := res.RowsAffected()
	if err != nil {
		return 0, fmt.Errorf("purge terminal operator key secrets: %w", err)
	}
	return int(n), nil
}

// approveOperatorKeyLocal is ApproveOperatorKey at schema version 4: in one
// transaction the row becomes active with the key's verifier, only while it is
// still requested and owned by this site, and the key goes into the site-local
// table.
func (s *Store) approveOperatorKeyLocal(ctx context.Context, id, decidedBy, secret string, now int64) (*OperatorKey, error) {
	tx, err := s.db.BeginTxx(ctx, nil)
	if err != nil {
		return nil, fmt.Errorf("approve operator key: begin: %w", err)
	}
	defer func() { _ = tx.Rollback() }()
	verifier := opkeysVerifier(secret)
	owned, args := s.ownerFilter("owner_site", []any{OperatorKeyActive, verifier, OperatorKeyFingerprint(secret), decidedBy, now, id, OperatorKeyRequested})
	res, err := tx.ExecContext(ctx, `
		UPDATE operator_keys
		   SET status = $1, verifier = $2, fingerprint = $3, decided_by = $4, decided_at = $5
		 WHERE id = $6 AND status = $7`+owned,
		args...)
	if err != nil {
		return nil, fmt.Errorf("approve operator key: %w", err)
	}
	n, err := res.RowsAffected()
	if err != nil {
		return nil, fmt.Errorf("approve operator key: count affected rows: %w", err)
	}
	if n != 1 {
		_ = tx.Rollback()
		if err := s.requireOwner(ctx, "operator_keys", id); err != nil {
			return nil, err
		}
		row, err := s.OperatorKey(ctx, id)
		if err != nil {
			return nil, err
		}
		return nil, fmt.Errorf("%w: %s", ErrOperatorKeyWrongState, row.Status)
	}
	if _, err := tx.ExecContext(ctx, `INSERT INTO operator_key_secrets (id, secret, created_at) VALUES ($1, $2, $3)`,
		id, secret, now); err != nil {
		return nil, fmt.Errorf("approve operator key: hold the key at this site: %w", err)
	}
	if err := tx.Commit(); err != nil {
		return nil, fmt.Errorf("approve operator key: commit: %w", err)
	}
	return s.OperatorKey(ctx, id)
}

// revokeOperatorKeyLocal is RevokeOperatorKey at schema version 4: the row
// becomes revoked and any secret this site still holds for it is deleted, in
// one transaction.
func (s *Store) revokeOperatorKeyLocal(ctx context.Context, id, revokedBy, note string) (*OperatorKey, error) {
	tx, err := s.db.BeginTxx(ctx, nil)
	if err != nil {
		return nil, fmt.Errorf("revoke operator key: begin: %w", err)
	}
	defer func() { _ = tx.Rollback() }()
	if _, err := tx.ExecContext(ctx, `
		UPDATE operator_keys SET status = $1, revoked_by = $2, revoked_at = $3, note = $4 WHERE id = $5`,
		OperatorKeyRevoked, revokedBy, time.Now().Unix(), strings.TrimSpace(note), id); err != nil {
		return nil, fmt.Errorf("revoke operator key: %w", err)
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM operator_key_secrets WHERE id = $1`, id); err != nil {
		return nil, fmt.Errorf("revoke operator key: delete the key held at this site: %w", err)
	}
	if err := tx.Commit(); err != nil {
		return nil, fmt.Errorf("revoke operator key: commit: %w", err)
	}
	return s.OperatorKey(ctx, id)
}

// ActiveVerifiers satisfies opkeys.VerifierLister: for each active key that
// carries a verifier, its handle and verifier. Before schema version 4 no row
// carries one, so the map is empty.
func (s *Store) ActiveVerifiers(ctx context.Context, env string) (map[string]string, error) {
	out := map[string]string{}
	if !s.keysLocal {
		return out, nil
	}
	rows, err := s.ActiveOperatorKeys(ctx, env)
	if err != nil {
		return nil, err
	}
	for _, r := range rows {
		if r.Verifier != "" {
			out[r.Handle] = r.Verifier
		}
	}
	return out, nil
}

// TerminalHandles satisfies opkeys.TerminalLister: the handles with a rejected
// or revoked row, whether or not this site's copy says a key was issued.
func (s *Store) TerminalHandles(ctx context.Context, env string) ([]string, error) {
	where, args := `WHERE status IN ($1, $2)`, []any{OperatorKeyRejected, OperatorKeyRevoked}
	if strings.TrimSpace(env) != "" {
		where += ` AND env = $3`
		args = append(args, strings.TrimSpace(env))
	}
	rows, err := s.queryOperatorKeys(ctx, where+` ORDER BY handle`, args...)
	if err != nil {
		return nil, err
	}
	seen := map[string]bool{}
	out := make([]string, 0, len(rows))
	for _, r := range rows {
		if !seen[r.Handle] {
			seen[r.Handle] = true
			out = append(out, r.Handle)
		}
	}
	return out, nil
}

// opkeysVerifier is opkeys.Verifier, the form the portal reads: the sha256 of
// the key in hex. Kept here so the store does not import the writer.
func opkeysVerifier(secret string) string {
	sum := sha256.Sum256([]byte(secret))
	return hex.EncodeToString(sum[:])
}

// operatorKeyReconcileLockKey is the advisory lock the reconciler holds for a
// pass. Arbitrary but fixed.
const operatorKeyReconcileLockKey int64 = 0x676f61745f6f706b // "goat_opk"

// TryOperatorKeyReconcileLock satisfies opkeys.TickStore: it takes the
// database's operator-key reconcile lock without waiting, on a connection held
// until release. The lock is per database, and a site's console processes
// share one.
func (s *Store) TryOperatorKeyReconcileLock(ctx context.Context) (func(), bool, error) {
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return nil, false, err
	}
	var ok bool
	if err := conn.QueryRowContext(ctx, `SELECT pg_try_advisory_lock($1)`, operatorKeyReconcileLockKey).Scan(&ok); err != nil {
		_ = conn.Close()
		return nil, false, err
	}
	if !ok {
		_ = conn.Close()
		return nil, false, nil
	}
	return func() {
		_, _ = conn.ExecContext(context.WithoutCancel(ctx), `SELECT pg_advisory_unlock($1)`, operatorKeyReconcileLockKey)
		_ = conn.Close()
	}, true, nil
}
