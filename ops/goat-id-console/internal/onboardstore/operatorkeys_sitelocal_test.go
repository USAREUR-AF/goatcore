package onboardstore

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"slices"
	"testing"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

// Schema version 4 (operatorkeys_sitelocal.go): an operator key's secret is
// held only in operator_key_secrets, a table at the approving site that joins
// no replication set, and the replicated row carries the key's verifier
// (design island-mode-multi-writer.md §3.2).

func sha256Hex(s string) string {
	sum := sha256.Sum256([]byte(s))
	return hex.EncodeToString(sum[:])
}

func countWhere(t *testing.T, s *Store, query string, args ...any) int {
	t.Helper()
	var n int
	if err := s.DB().GetContext(context.Background(), &n, query, args...); err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	return n
}

// The site-local tables are never among the tables the harness and the
// replication-set role put in a set, nor among the tables store-migrate copies.
func TestOperatorKeySiteLocalTablesAreNotReplicated(t *testing.T) {
	for _, local := range []string{"operator_key_secrets", "operator_key_refused"} {
		if slices.Contains(Tables, local) || slices.Contains(OwnedTables, local) {
			t.Fatalf("%s is in Tables or OwnedTables; it must stay at its site", local)
		}
	}
}

// Version 4 moves every uncollected secret out of operator_keys into the
// site-local table, writes the verifier for it, and leaves no secret in
// operator_keys, including on a row that was collected and then revoked and on
// a revoked row an older build left a secret on.
func TestSchemaVersion4LeavesNoSecretInOperatorKeys(t *testing.T) {
	ctx := context.Background()
	dsn := pgtest.DSN(t)
	single, err := Open(dsn)
	if err != nil {
		t.Fatal(err)
	}
	uncollected := requestedOperatorKey(t, single)
	approved, err := single.ApproveOperatorKey(ctx, uncollected.ID, "admin", nil)
	if err != nil || approved.Secret == "" {
		t.Fatalf("approve: %+v, %v", approved, err)
	}
	collectedRevoked := requestedOperatorKey(t, single)
	if _, err := single.ApproveOperatorKey(ctx, collectedRevoked.ID, "admin", nil); err != nil {
		t.Fatal(err)
	}
	if _, err := single.CollectOperatorKey(ctx, collectedRevoked.ID, collectedRevoked.Handle); err != nil {
		t.Fatal(err)
	}
	if _, err := single.RevokeOperatorKey(ctx, collectedRevoked.ID, "admin", ""); err != nil {
		t.Fatal(err)
	}
	leftOver := requestedOperatorKey(t, single)
	if _, err := single.ApproveOperatorKey(ctx, leftOver.ID, "admin", nil); err != nil {
		t.Fatal(err)
	}
	if _, err := single.DB().ExecContext(ctx, `UPDATE operator_keys SET status = 'revoked' WHERE id = $1`, leftOver.ID); err != nil {
		t.Fatal(err)
	}
	// What versions 2 and 3 leave behind.
	for _, sql := range []string{ownerSiteSQL, ownerSiteKeysSQL} {
		if _, err := single.DB().ExecContext(ctx, sql); err != nil {
			t.Fatal(err)
		}
	}
	_ = single.Close()
	pgtest.StampSchemaVersion(t, dsn, 2)
	pgtest.StampSchemaVersion(t, dsn, 3)

	a := openAt(t, dsn, siteHub)
	if v := schemaVersion(t, a); v != 4 {
		t.Fatalf("schema version = %d, want 4", v)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_keys WHERE secret <> ''`); n != 0 {
		t.Fatalf("%d operator_keys rows still hold a secret after version 4", n)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_key_secrets`); n != 1 {
		t.Fatalf("operator_key_secrets holds %d rows, want 1 (the uncollected active key only)", n)
	}
	got, err := a.OperatorKey(ctx, uncollected.ID)
	if err != nil || got.Verifier != sha256Hex(approved.Secret) || !got.Deliverable() {
		t.Fatalf("uncollected key after version 4 = %+v, %v; want its verifier and still deliverable", got, err)
	}
	secret, err := a.CollectOperatorKey(ctx, uncollected.ID, uncollected.Handle)
	if err != nil || secret != approved.Secret {
		t.Fatalf("collect after version 4 = %q, %v; want the key approved before it", secret, err)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_key_secrets`); n != 0 {
		t.Fatalf("operator_key_secrets holds %d rows after the collection, want 0", n)
	}
	if _, err := a.CollectOperatorKey(ctx, uncollected.ID, uncollected.Handle); !errors.Is(err, ErrOperatorKeyAlreadyDelivered) {
		t.Fatalf("second collect: err = %v, want ErrOperatorKeyAlreadyDelivered", err)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_key_secrets WHERE id IN ($1, $2)`, collectedRevoked.ID, leftOver.ID); n != 0 {
		t.Fatalf("operator_key_secrets holds %d rows for the revoked keys, want 0", n)
	}
	for _, id := range []string{collectedRevoked.ID, leftOver.ID} {
		k, err := a.OperatorKey(ctx, id)
		if err != nil || k.Status != OperatorKeyRevoked || k.Secret != "" || k.Verifier != "" {
			t.Fatalf("revoked key %s after version 4 = %+v, %v; want revoked with no secret and no verifier", id, k, err)
		}
	}
	// From version 4 on, operator_keys refuses a secret.
	if _, err := a.DB().ExecContext(ctx, `UPDATE operator_keys SET secret = 'op_x' WHERE id = $1`, collectedRevoked.ID); err == nil {
		t.Fatal("operator_keys took a secret at version 4")
	}
}

// At version 4 an approval writes the verifier on the replicated row and the
// secret only into the site-local table; the collection hands it over once and
// deletes it.
func TestApprovalAtVersion4KeepsTheSecretAtTheSite(t *testing.T) {
	ctx := context.Background()
	dsn := pgtest.DSN(t)
	a := openAt(t, dsn, siteHub)
	k := requestedOperatorKey(t, a)
	row, err := a.ApproveOperatorKey(ctx, k.ID, "admin", nil)
	if err != nil || row.Secret == "" || row.Status != OperatorKeyActive {
		t.Fatalf("approve = %+v, %v", row, err)
	}
	var stored, verifier string
	if err := a.DB().QueryRowContext(ctx, `SELECT secret, verifier FROM operator_keys WHERE id = $1`, k.ID).Scan(&stored, &verifier); err != nil {
		t.Fatal(err)
	}
	if stored != "" || verifier != sha256Hex(row.Secret) || row.Verifier != verifier {
		t.Fatalf("operator_keys secret = %q, verifier = %q (row %q); want no secret and sha256 of the key", stored, verifier, row.Verifier)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_key_secrets WHERE id = $1 AND secret = $2`, k.ID, row.Secret); n != 1 {
		t.Fatalf("operator_key_secrets rows for the key = %d, want 1", n)
	}
	secret, err := a.CollectOperatorKeyAs(ctx, k.ID, k.Handle, "")
	if err != nil || secret != row.Secret {
		t.Fatalf("collect = %q, %v", secret, err)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_key_secrets WHERE id = $1`, k.ID); n != 0 {
		t.Fatalf("the secret is still held after its collection")
	}
	if _, err := a.CollectOperatorKeyAs(ctx, k.ID, k.Handle, ""); !errors.Is(err, ErrOperatorKeyAlreadyDelivered) {
		t.Fatalf("second collect: err = %v, want ErrOperatorKeyAlreadyDelivered", err)
	}
	if u, err := a.UncollectedOperatorKeys(ctx, 1<<62); err != nil || len(u) != 0 {
		t.Fatalf("uncollected after collection = %d rows, %v", len(u), err)
	}
}

// A revoke of a key nobody collected deletes its secret at the site, so it can
// never be handed over.
func TestRevokeAtVersion4DeletesTheUncollectedSecret(t *testing.T) {
	ctx := context.Background()
	dsn := pgtest.DSN(t)
	a := openAt(t, dsn, siteHub)
	k := requestedOperatorKey(t, a)
	if _, err := a.ApproveOperatorKey(ctx, k.ID, "admin", nil); err != nil {
		t.Fatal(err)
	}
	if u, err := a.UncollectedOperatorKeys(ctx, 1<<62); err != nil || len(u) != 1 || u[0].Verifier == "" {
		t.Fatalf("uncollected before the revoke = %+v, %v; want the one key with its verifier", u, err)
	}
	if _, err := a.RevokeOperatorKey(ctx, k.ID, "admin", ""); err != nil {
		t.Fatal(err)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_key_secrets WHERE id = $1`, k.ID); n != 0 {
		t.Fatal("the revoked key's secret is still held")
	}
	if _, err := a.CollectOperatorKeyAs(ctx, k.ID, k.Handle, ""); !errors.Is(err, ErrOperatorKeyWrongState) {
		t.Fatalf("collect after revoke: err = %v, want ErrOperatorKeyWrongState", err)
	}
}

// A single-site console opened on a version 4 store (a goatnet back to one
// site) keeps the secret at the site too: the store's version, not the site
// setting, decides where the secret goes.
func TestSingleSiteOnAVersion4StoreKeepsTheSecretLocal(t *testing.T) {
	ctx := context.Background()
	dsn := pgtest.DSN(t)
	_ = openAt(t, dsn, siteHub)
	single, err := Open(dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = single.Close() })
	k := requestedOperatorKey(t, single)
	row, err := single.ApproveOperatorKey(ctx, k.ID, "admin", nil)
	if err != nil || row.Verifier != sha256Hex(row.Secret) {
		t.Fatalf("single-site approve on a version 4 store = %+v, %v", row, err)
	}
	if secret, err := single.CollectOperatorKey(ctx, k.ID, k.Handle); err != nil || secret != row.Secret {
		t.Fatalf("collect = %q, %v", secret, err)
	}
}

// The secret a site minted for an approval that lost, across a cut, to a
// revoke made elsewhere is deleted by the sweep once the row is terminal here.
func TestTerminalKeySecretIsPurged(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	won := requestedOperatorKey(t, a)
	if _, err := a.ApproveOperatorKey(ctx, won.ID, "admin", nil); err != nil {
		t.Fatal(err)
	}
	lost := requestedOperatorKey(t, a)
	if _, err := a.ApproveOperatorKey(ctx, lost.ID, "admin", nil); err != nil {
		t.Fatal(err)
	}
	// The revoke arrives from another site: the row changes, this site's
	// secret is not touched by it.
	if _, err := a.DB().ExecContext(ctx, `UPDATE operator_keys SET status = 'revoked' WHERE id = $1`, lost.ID); err != nil {
		t.Fatal(err)
	}
	if n, err := a.PurgeTerminalOperatorKeySecrets(ctx); err != nil || n != 1 {
		t.Fatalf("purge = %d, %v; want 1", n, err)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_key_secrets WHERE id = $1`, won.ID); n != 1 {
		t.Fatal("the active key's secret was purged")
	}
}

// Two console processes at one site share its database: the reconcile lock
// lets one reconcile at a time.
func TestOperatorKeyReconcileLockIsHeldByOneProcess(t *testing.T) {
	ctx := context.Background()
	dsn := pgtest.DSN(t)
	a := openAt(t, dsn, siteHub)
	b := openAt(t, dsn, siteHub)
	release, ok, err := a.TryOperatorKeyReconcileLock(ctx)
	if err != nil || !ok {
		t.Fatalf("first lock = %v, %v", ok, err)
	}
	if _, ok, err := b.TryOperatorKeyReconcileLock(ctx); err != nil || ok {
		t.Fatalf("second lock while held = %v, %v; want not taken", ok, err)
	}
	release()
	release2, ok, err := b.TryOperatorKeyReconcileLock(ctx)
	if err != nil || !ok {
		t.Fatalf("lock after release = %v, %v", ok, err)
	}
	release2()
}

// At version 4 a reject changes the key only while it is still requested: an
// approval that lands between the reject's read and its write is kept, and the
// reject reports the state it found.
func TestRejectAtVersion4ChangesOnlyARequestedKey(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	k := requestedOperatorKey(t, a)
	operatorKeyLocalBeforeWrite = func(id string) {
		if _, err := a.ApproveOperatorKey(ctx, id, "approver", nil); err != nil {
			t.Errorf("approve between the reject's read and write: %v", err)
		}
	}
	t.Cleanup(func() { operatorKeyLocalBeforeWrite = nil })
	if _, err := a.RejectOperatorKey(ctx, k.ID, "admin", "no", nil); !errors.Is(err, ErrOperatorKeyWrongState) {
		t.Fatalf("reject after a concurrent approval: err = %v, want ErrOperatorKeyWrongState", err)
	}
	got, err := a.OperatorKey(ctx, k.ID)
	if err != nil || got.Status != OperatorKeyActive || got.DecidedBy != "approver" {
		t.Fatalf("key after the refused reject = %+v, %v; want the approval kept", got, err)
	}
}

// At version 4 a revoke reads the key's state with the row locked and writes
// only that state, so it always wins and is idempotent on a revoked key.
func TestRevokeAtVersion4WinsAndIsIdempotent(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	k := requestedOperatorKey(t, a)
	if _, err := a.ApproveOperatorKey(ctx, k.ID, "admin", nil); err != nil {
		t.Fatal(err)
	}
	first, err := a.RevokeOperatorKey(ctx, k.ID, "admin", "gone")
	if err != nil || first.Status != OperatorKeyRevoked {
		t.Fatalf("revoke = %+v, %v", first, err)
	}
	again, err := a.RevokeOperatorKey(ctx, k.ID, "someone-else", "again")
	if err != nil || again.RevokedBy != "admin" || again.RevokedAt != first.RevokedAt {
		t.Fatalf("second revoke = %+v, %v; want the first revoke kept", again, err)
	}
}

// The reconciler's lock, taken by a decision while it writes or removes a key
// file, keeps a reconcile pass out until the decision is done.
func TestOperatorKeyDecisionLockKeepsTheReconcilerOut(t *testing.T) {
	ctx := context.Background()
	dsn := pgtest.DSN(t)
	a := openAt(t, dsn, siteHub)
	b := openAt(t, dsn, siteHub)
	ran := false
	err := a.WithOperatorKeyReconcileLock(ctx, func() error {
		ran = true
		if _, ok, err := b.TryOperatorKeyReconcileLock(ctx); err != nil || ok {
			t.Errorf("reconcile lock during a decision = %v, %v; want not taken", ok, err)
		}
		return nil
	})
	if err != nil || !ran {
		t.Fatalf("WithOperatorKeyReconcileLock = %v, ran %v", err, ran)
	}
	release, ok, err := b.TryOperatorKeyReconcileLock(ctx)
	if err != nil || !ok {
		t.Fatalf("reconcile lock after the decision = %v, %v", ok, err)
	}
	release()
}

// Many decisions waiting for the reconcile lock at once do not take every
// pooled connection: the holder still gets one for its own queries, and each
// waiter gets the lock in turn.
func TestOperatorKeyDecisionLockDoesNotExhaustThePool(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	a := openAt(t, pgtest.DSN(t), siteHub)
	k := requestedOperatorKey(t, a)
	release, err := a.LockOperatorKeyReconcile(ctx)
	if err != nil {
		t.Fatal(err)
	}
	const waiters = 12
	done := make(chan error, waiters)
	for i := 0; i < waiters; i++ {
		go func() {
			done <- a.WithOperatorKeyReconcileLock(ctx, func() error {
				_, err := a.OperatorKey(ctx, k.ID)
				return err
			})
		}()
	}
	time.Sleep(500 * time.Millisecond) // let the waiters queue
	if _, err := a.OperatorKey(ctx, k.ID); err != nil {
		t.Fatalf("the lock holder's own query while %d decisions wait: %v", waiters, err)
	}
	release()
	for i := 0; i < waiters; i++ {
		if err := <-done; err != nil {
			t.Fatalf("waiter %d: %v", i, err)
		}
	}
}
