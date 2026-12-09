package orgstore

import (
	"context"
	"errors"
	"fmt"
	"testing"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

// With a site, a merge and an unmerge are refused while a subscription of the
// org registry is not replicating, and made once every one is (rule X12,
// inventory C35). The test sets the store's own count function in its schema;
// the partition harness scenario console-x12-merge-refused-while-cut-off reads
// Spock's subscriptions across a real cut.
func TestMergeIsRefusedWhileCutOff(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	base := fmt.Sprintf("h-%d", time.Now().UnixNano())
	x, y := base+"-x", base+"-y"
	mk(t, a, x)
	mk(t, a, y)
	notReplicating := func(n int) {
		t.Helper()
		if _, err := a.db.ExecContext(ctx, fmt.Sprintf(
			`CREATE OR REPLACE FUNCTION orgs_subscriptions_not_replicating() RETURNS bigint LANGUAGE sql AS 'SELECT %d::bigint'`, n)); err != nil {
			t.Fatal(err)
		}
	}

	notReplicating(1)
	if err := a.MergeOrg(x, y, "op", "cut off", true); !errors.Is(err, ErrCutOff) {
		t.Fatalf("merge while cut off: err = %v, want ErrCutOff", err)
	}
	var status string
	if err := a.db.GetContext(ctx, &status, `SELECT status FROM orgs WHERE id = $1`, x); err != nil || status != "active" {
		t.Fatalf("after the refused merge %s is %q, %v; want active", x, status, err)
	}
	notReplicating(0)
	if err := a.MergeOrg(x, y, "op", "joined", true); err != nil {
		t.Fatalf("merge while replicating: %v", err)
	}
	notReplicating(2)
	if err := a.UnmergeOrg(x, "op"); !errors.Is(err, ErrCutOff) {
		t.Fatalf("unmerge while cut off: err = %v, want ErrCutOff", err)
	}
	notReplicating(0)
	if err := a.UnmergeOrg(x, "op"); err != nil {
		t.Fatalf("unmerge while replicating: %v", err)
	}
}

// A single-site store has no peers and never refuses a merge for replication.
func TestSingleSiteMergeHasNoReplicationCheck(t *testing.T) {
	s, err := Open(pgtest.DSN(t))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = s.Close() })
	base := fmt.Sprintf("h-%d", time.Now().UnixNano())
	mk(t, s, base+"-x")
	mk(t, s, base+"-y")
	if err := s.MergeOrg(base+"-x", base+"-y", "op", "single site", true); err != nil {
		t.Fatalf("single-site merge: %v", err)
	}
}

// The cut-off check reads Spock's tables and calls no spock function. It
// counts the subscriptions of this database's Spock node that are not
// replicating, the answer spock.sub_show_status() gives: a subscription
// replicates while its apply worker runs and its own sync status is 'r'. The
// check reads 0 where Spock is not installed and where it is installed and the
// database is not yet a node. The test makes stand-ins for Spock's tables
// inside one transaction and rolls it back, so other tests on the server never
// see them, and stands in for the apply worker with a second session named as
// Spock names the worker; it runs as the bootstrap superuser, the role Spock
// starts its workers as.
func TestCutOffCheckReadsSpockTables(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	var boot bool
	if err := a.db.GetContext(ctx, &boot, `SELECT usesysid = 10 FROM pg_stat_activity WHERE pid = pg_backend_pid()`); err != nil {
		t.Fatal(err)
	}
	if !boot {
		t.Fatalf("%s must log in as the bootstrap superuser (oid 10) for the stand-in apply worker", pgtest.EnvDSN)
	}
	if _, err := a.db.ExecContext(ctx, `CREATE SCHEMA IF NOT EXISTS spock`); err != nil {
		t.Fatal(err)
	}
	worker, err := a.db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = worker.Close() })
	var workerName string
	if err := worker.QueryRowContext(ctx, `SELECT format('spock apply %s:%s', oid, 4242) FROM pg_database WHERE datname = current_database()`).Scan(&workerName); err != nil {
		t.Fatal(err)
	}
	applyWorker := func(running bool) {
		t.Helper()
		name := ""
		if running {
			name = workerName
		}
		if _, err := worker.ExecContext(ctx, `SELECT set_config('application_name', $1, false)`, name); err != nil {
			t.Fatal(err)
		}
	}
	tx, err := a.db.BeginTxx(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = tx.Rollback() })
	exec := func(q string) {
		t.Helper()
		if _, err := tx.ExecContext(ctx, q); err != nil {
			t.Fatalf("%s: %v", q, err)
		}
	}
	want := func(what string, n int64) {
		t.Helper()
		var got int64
		// A transaction reads pg_stat_activity once; each check reads it anew.
		exec(`SELECT pg_stat_clear_snapshot()`)
		if err := tx.GetContext(ctx, &got, `SELECT orgs_subscriptions_not_replicating()`); err != nil {
			t.Fatalf("%s: %v", what, err)
		}
		if got != n {
			t.Fatalf("%s: %d subscription(s) not replicating, want %d", what, got, n)
		}
	}

	var installed bool
	if err := tx.GetContext(ctx, &installed, `SELECT to_regclass('spock.subscription') IS NOT NULL`); err != nil {
		t.Fatal(err)
	}
	if installed {
		t.Fatal("the test server holds a committed spock.subscription; tests make Spock's tables only inside a rolled-back transaction")
	}
	want("no spock", 0)

	exec(`CREATE TABLE spock.subscription (sub_id oid, sub_name name, sub_target oid, sub_enabled boolean)`)
	exec(`CREATE TABLE spock.local_node (node_id oid, node_local_interface oid)`)
	exec(`CREATE TABLE spock.local_sync_status (sync_kind "char", sync_subid oid, sync_nspname name, sync_relname name, sync_status "char")`)
	// Subscription 4242 is this node's (node 1); its own sync row is 'r', a
	// table's row of it is not, which does not count.
	exec(`INSERT INTO spock.subscription VALUES (4242, 'sub_a', 1, true)`)
	exec(`INSERT INTO spock.local_sync_status VALUES ('f', 4242, NULL, NULL, 'r'), ('d', 4242, 'public', 'orgs', 'i')`)
	applyWorker(true)
	want("spock installed, no node", 0)

	exec(`INSERT INTO spock.local_node VALUES (1, 1)`)
	want("a node with one subscription replicating", 0)

	exec(`INSERT INTO spock.subscription VALUES (4343, 'sub_other', 2, true)`)
	want("a subscription of another node does not count", 0)
	exec(`DELETE FROM spock.subscription WHERE sub_id = 4343`)

	applyWorker(false)
	want("a subscription with no apply worker (down)", 1)

	exec(`UPDATE spock.subscription SET sub_enabled = false WHERE sub_id = 4242`)
	want("a disabled subscription", 1)
	exec(`UPDATE spock.subscription SET sub_enabled = true WHERE sub_id = 4242`)
	applyWorker(true)
	want("enabled again with its apply worker", 0)

	exec(`UPDATE spock.local_sync_status SET sync_status = 'i' WHERE sync_subid = 4242 AND sync_nspname IS NULL`)
	want("its sync status not 'r' (initializing)", 1)

	exec(`DELETE FROM spock.local_sync_status WHERE sync_subid = 4242 AND sync_nspname IS NULL`)
	want("no sync status of its own", 1)
}
