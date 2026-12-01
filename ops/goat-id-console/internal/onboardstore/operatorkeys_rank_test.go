package onboardstore

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"strings"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

// R2: operator_keys.status is an absorbing rank, requested < active <
// rejected < revoked, and a change may only move up (operatorkeys_rank.go).
// An operator key is never reinstated: a new key is a new row.

func setStatus(ctx context.Context, q interface {
	ExecContext(context.Context, string, ...any) (sql.Result, error)
}, id, status string) (int64, error) {
	res, err := q.ExecContext(ctx, `UPDATE operator_keys SET status = $1 WHERE id = $2`, status, id)
	if err != nil {
		return 0, err
	}
	return res.RowsAffected()
}

func keyStatusOf(t *testing.T, s *Store, id string) string {
	t.Helper()
	var st string
	if err := s.DB().GetContext(context.Background(), &st, `SELECT status FROM operator_keys WHERE id = $1`, id); err != nil {
		t.Fatal(err)
	}
	return st
}

// A local write may move a key's status up the rank and never down.
func TestOperatorKeyStatusOnlyMovesUpLocally(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	up := map[[2]string]bool{
		{"requested", "active"}: true, {"requested", "rejected"}: true, {"requested", "revoked"}: true,
		{"active", "rejected"}: true, {"active", "revoked"}: true, {"rejected", "revoked"}: true,
	}
	order := []string{"requested", "active", "rejected", "revoked"}
	for _, from := range order {
		for _, to := range order {
			k := requestedOperatorKey(t, a)
			if from != "requested" {
				if _, err := setStatus(ctx, a.DB(), k.ID, from); err != nil {
					t.Fatalf("set %s: %v", from, err)
				}
			}
			_, err := setStatus(ctx, a.DB(), k.ID, to)
			switch {
			case from == to || up[[2]string{from, to}]:
				if err != nil {
					t.Errorf("%s -> %s refused: %v", from, to, err)
				}
			default:
				if err == nil {
					t.Errorf("%s -> %s was applied; a key's status never moves down", from, to)
				}
				if got := keyStatusOf(t, a, k.ID); got != from {
					t.Errorf("%s -> %s left %s", from, to, got)
				}
			}
		}
	}
	k := requestedOperatorKey(t, a)
	if _, err := setStatus(ctx, a.DB(), k.ID, "reinstated"); err == nil {
		t.Error("an unknown status was applied")
	}
}

// applySession is one connection that looks to the trigger like Spock's apply
// worker: a replication origin is set up in the session and the session
// replication role is replica.
func applySession(t *testing.T, s *Store) *sql.Conn {
	t.Helper()
	ctx := context.Background()
	var b [6]byte
	if _, err := rand.Read(b[:]); err != nil {
		t.Fatal(err)
	}
	origin := "goat_test_" + hex.EncodeToString(b[:])
	conn, err := s.DB().Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `SELECT pg_replication_origin_create($1)`, origin); err != nil {
		t.Fatalf("create replication origin (the test server's user must be a superuser): %v", err)
	}
	t.Cleanup(func() {
		_, _ = conn.ExecContext(context.Background(), `SELECT pg_replication_origin_session_reset()`)
		_, _ = conn.ExecContext(context.Background(), `SELECT pg_replication_origin_drop($1)`, origin)
		_ = conn.Close()
	})
	if _, err := conn.ExecContext(ctx, `SELECT pg_replication_origin_session_setup($1)`, origin); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `SET session_replication_role = replica`); err != nil {
		t.Fatal(err)
	}
	return conn
}

// At apply a change that would move a key's status down is refused: the row
// keeps its status, nothing is raised (replication goes on), and the refusal
// is recorded at the site as 'refused'. A change up the rank, or one that
// keeps the status, is applied.
func TestOperatorKeyDownwardChangeIsRefusedAtApply(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	revoked := requestedOperatorKey(t, a)
	if _, err := a.RevokeOperatorKey(ctx, revoked.ID, "admin", ""); err != nil {
		t.Fatal(err)
	}
	rejected := requestedOperatorKey(t, a)
	if _, err := a.RejectOperatorKey(ctx, rejected.ID, "admin", "no", nil); err != nil {
		t.Fatal(err)
	}
	active := requestedOperatorKey(t, a)
	if _, err := a.ApproveOperatorKey(ctx, active.ID, "admin", nil); err != nil {
		t.Fatal(err)
	}
	apply := applySession(t, a)

	for _, c := range []struct{ id, had, received string }{
		{revoked.ID, "revoked", "active"},
		{rejected.ID, "rejected", "active"},
		{active.ID, "active", "requested"},
	} {
		n, err := setStatus(ctx, apply, c.id, c.received)
		if err != nil {
			t.Fatalf("%s -> %s at apply raised %v; a refusal at apply must not stop replication", c.had, c.received, err)
		}
		if n != 0 || keyStatusOf(t, a, c.id) != c.had {
			t.Fatalf("%s -> %s at apply: %d rows changed, status now %s; want refused", c.had, c.received, n, keyStatusOf(t, a, c.id))
		}
		if got := countWhere(t, a, `SELECT count(*) FROM operator_key_refused
			WHERE key_id = $1 AND status_had = $2 AND status_received = $3 AND outcome = 'refused' AND reasserted_at IS NULL`,
			c.id, c.had, c.received); got != 1 {
			t.Fatalf("%s -> %s at apply: %d refusal records, want 1", c.had, c.received, got)
		}
	}
	// Up the rank, and the same status, apply with no record.
	if n, err := setStatus(ctx, apply, active.ID, "revoked"); err != nil || n != 1 {
		t.Fatalf("active -> revoked at apply: %d rows, %v; want applied", n, err)
	}
	if n, err := setStatus(ctx, apply, rejected.ID, "rejected"); err != nil || n != 1 {
		t.Fatalf("rejected -> rejected at apply: %d rows, %v; want applied", n, err)
	}
	if got := countWhere(t, a, `SELECT count(*) FROM operator_key_refused`); got != 3 {
		t.Fatalf("refusal records = %d, want 3", got)
	}
}

// A local session with the replica role and no replication origin is not an
// apply: a downward change there is still refused with an error. The trigger
// fires in both roles (ENABLE ALWAYS).
func TestOperatorKeyRankTriggerFiresInReplicaRole(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	if got := countWhere(t, a, `SELECT count(*) FROM pg_trigger
		WHERE tgrelid = 'operator_keys'::regclass AND tgname = 'operator_keys_status_rank' AND tgenabled = 'A'`); got != 1 {
		t.Fatal("operator_keys_status_rank is not ENABLE ALWAYS")
	}
	// A column trigger (UPDATE OF status) does not fire for a change Spock
	// applies: the apply worker names no updated columns. Measured in the
	// partition harness, where an UPDATE OF trigger let a replicated
	// revoked -> active through.
	var def string
	if err := a.DB().GetContext(ctx, &def, `SELECT pg_get_triggerdef(oid) FROM pg_trigger
		WHERE tgrelid = 'operator_keys'::regclass AND tgname = 'operator_keys_status_rank'`); err != nil {
		t.Fatal(err)
	}
	if strings.Contains(def, "UPDATE OF") {
		t.Fatalf("operator_keys_status_rank is a column trigger (%s); it must fire on every UPDATE", def)
	}
	k := requestedOperatorKey(t, a)
	if _, err := a.RevokeOperatorKey(ctx, k.ID, "admin", ""); err != nil {
		t.Fatal(err)
	}
	conn, err := a.DB().Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = conn.Close() }()
	if _, err := conn.ExecContext(ctx, `SET session_replication_role = replica`); err != nil {
		t.Fatal(err)
	}
	if _, err := setStatus(ctx, conn, k.ID, "active"); err == nil {
		t.Fatal("revoked -> active in a local replica-role session was applied")
	}
	_, _ = conn.ExecContext(ctx, `RESET session_replication_role`)
}

// The site that refused a change at apply writes its own row again, as a local
// change, so the site that sent the lower status receives the higher one: the
// sender may have kept its own later write over this site's earlier one
// (whole-row last-write-wins), and this write is later than both.
func TestRefusedOperatorKeyIsWrittenAgainLocally(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	k := requestedOperatorKey(t, a)
	if _, err := a.RevokeOperatorKey(ctx, k.ID, "admin", ""); err != nil {
		t.Fatal(err)
	}
	apply := applySession(t, a)
	if _, err := setStatus(ctx, apply, k.ID, "active"); err != nil {
		t.Fatal(err)
	}
	var before string
	if err := a.DB().GetContext(ctx, &before, `SELECT xmin::text FROM operator_keys WHERE id = $1`, k.ID); err != nil {
		t.Fatal(err)
	}
	n, err := a.ReassertRefusedOperatorKeys(ctx)
	if err != nil || n != 1 {
		t.Fatalf("reassert = %d, %v; want 1", n, err)
	}
	var after string
	if err := a.DB().GetContext(ctx, &after, `SELECT xmin::text FROM operator_keys WHERE id = $1`, k.ID); err != nil {
		t.Fatal(err)
	}
	if after == before || keyStatusOf(t, a, k.ID) != OperatorKeyRevoked {
		t.Fatalf("row version %s -> %s, status %s; want a new local version, still revoked", before, after, keyStatusOf(t, a, k.ID))
	}
	if got := countWhere(t, a, `SELECT count(*) FROM operator_key_refused WHERE reasserted_at IS NULL`); got != 0 {
		t.Fatalf("%d refusals not marked written again", got)
	}
	if n, err := a.ReassertRefusedOperatorKeys(ctx); err != nil || n != 0 {
		t.Fatalf("second reassert at once = %d, %v; want 0", n, err)
	}
	// The write goes again at growing gaps (1, 10, 100 and 1000 minutes after
	// the last), so a site whose clock runs behind the other's still ends up
	// with the later write; five writes in all.
	backdate := func(minutes int) {
		t.Helper()
		if _, err := a.DB().ExecContext(ctx, `UPDATE operator_key_refused
			SET reasserted_at = reasserted_at - make_interval(mins => $1)`, minutes); err != nil {
			t.Fatal(err)
		}
	}
	for i, gap := range []int{1, 10, 100, 1000} {
		backdate(gap - 1)
		if n, err := a.ReassertRefusedOperatorKeys(ctx); err != nil || n != 0 {
			t.Fatalf("write %d before its gap = %d, %v; want 0", i+2, n, err)
		}
		backdate(2)
		if n, err := a.ReassertRefusedOperatorKeys(ctx); err != nil || n != 1 {
			t.Fatalf("write %d after its gap = %d, %v; want 1", i+2, n, err)
		}
	}
	backdate(100000)
	if n, err := a.ReassertRefusedOperatorKeys(ctx); err != nil || n != 0 {
		t.Fatalf("a sixth write = %d, %v; want none", n, err)
	}
	// A refusal written again five times is deleted 30 days after it was made.
	if _, err := a.DB().ExecContext(ctx, `UPDATE operator_key_refused SET at = at - interval '31 days'`); err != nil {
		t.Fatal(err)
	}
	if _, err := a.ReassertRefusedOperatorKeys(ctx); err != nil {
		t.Fatal(err)
	}
	if got := countWhere(t, a, `SELECT count(*) FROM operator_key_refused`); got != 0 {
		t.Fatalf("%d refusals kept after 30 days", got)
	}
}
