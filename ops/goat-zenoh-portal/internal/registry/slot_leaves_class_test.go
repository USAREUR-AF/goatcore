package registry

import (
	"context"
	"slices"
	"strings"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/pgstore"
	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/pgtest"
)

// Design island-mode-multi-writer.md §5.3: slot_leaves is class 1, its
// superseded_at class 2. The table replicates, so a site that later holds a
// slot's range sees every leaf still valid for it.

func TestSlotLeavesAreReplicated(t *testing.T) {
	if !slices.Contains(ReplicatedTables, "slot_leaves") {
		t.Error("slot_leaves is not in ReplicatedTables")
	}
	if slices.Contains(TablesSince1, "slot_leaves") {
		t.Error("slot_leaves is still in TablesSince1, which no replication set carries")
	}
}

// leafFixture records one leaf for an assigned slot and returns the slot id
// and the leaf's id.
func leafFixture(t *testing.T, r *Registry) (string, string) {
	t.Helper()
	ctx := context.Background()
	if _, err := r.InitializeSlotPool(ctx, "leafclass", 2); err != nil {
		t.Fatal(err)
	}
	s, err := r.AllocateSlot(ctx, "sys-leafclass")
	if err != nil {
		t.Fatal(err)
	}
	if err := r.RecordSlotLeaf(ctx, SlotLeaf{SlotID: s.SlotID, Generation: s.Generation, Serial: "ab01",
		NotBefore: 1, NotAfter: SlotLeafClock().Unix() + 86400}); err != nil {
		t.Fatal(err)
	}
	var id string
	if err := r.db.Get(&id, `SELECT id::text FROM slot_leaves WHERE slot_id = $1 AND serial = 'ab01'`, s.SlotID); err != nil {
		t.Fatal(err)
	}
	return s.SlotID, id
}

func TestSlotLeafIDIsTextMadeAtTheWritingSite(t *testing.T) {
	r := testRegistry(t)
	_, id := leafFixture(t, r)
	var typ string
	if err := r.db.Get(&typ, `SELECT data_type FROM information_schema.columns WHERE table_name = 'slot_leaves' AND column_name = 'id'`); err != nil {
		t.Fatal(err)
	}
	if typ != "text" {
		t.Errorf("slot_leaves.id is %s, want text", typ)
	}
	// A number from a per-site sequence would collide with the other
	// site's rows once the table replicates.
	if strings.Trim(id, "0123456789") == "" {
		t.Errorf("a new leaf's id is %q, a sequence number", id)
	}
}

func TestSlotLeafRowsChangeOnlyAsTheDesignAllows(t *testing.T) {
	r := testRegistry(t)
	ctx := context.Background()
	slot, id := leafFixture(t, r)
	for _, q := range []string{
		`DELETE FROM slot_leaves WHERE id = $1`,
		`UPDATE slot_leaves SET not_after = 1 WHERE id = $1`,
		`UPDATE slot_leaves SET serial = 'cd02' WHERE id = $1`,
		`UPDATE slot_leaves SET slot_id = 'other' WHERE id = $1`,
		`UPDATE slot_leaves SET issued_for_custodian = 'c-1', not_after = 2 WHERE id = $1`,
	} {
		if _, err := r.db.ExecContext(ctx, q, id); err == nil {
			t.Errorf("accepted: %s", q)
		}
	}
	// Allowed: the late linkage of an identity, and the hub's start fill of
	// the custodian, each from empty, once.
	if _, err := r.db.ExecContext(ctx, `UPDATE slot_leaves SET issued_for_identity = 'id-1', late_attributed = 1 WHERE id = $1`, id); err != nil {
		t.Errorf("late linkage refused: %v", err)
	}
	if _, err := r.db.ExecContext(ctx, `UPDATE slot_leaves SET issued_for_identity = 'id-2' WHERE id = $1`, id); err == nil {
		t.Error("a second identity accepted over the first")
	}
	// The custodian is the hub's start fill (a handle becomes its anchor): a
	// portal with no site name is its own hub.
	if _, err := r.db.ExecContext(ctx, `UPDATE slot_leaves SET issued_for_custodian = 'c-1' WHERE id = $1`, id); err != nil {
		t.Errorf("custodian fill refused at the hub: %v", err)
	}
	if _, err := r.db.ExecContext(ctx, `UPDATE slot_leaves SET issued_for_custodian = 'c-anchor' WHERE id = $1`, id); err != nil {
		t.Errorf("custodian rewrite refused at the hub: %v", err)
	}
	// superseded_at is set once, from NULL, by the slot write that owns it.
	if err := r.RevokeSlot(ctx, slot); err != nil {
		t.Fatalf("revoke: %v", err)
	}
	var sup *int64
	if err := r.db.Get(&sup, `SELECT superseded_at FROM slot_leaves WHERE id = $1`, id); err != nil || sup == nil {
		t.Fatalf("revoke left superseded_at %v, %v", sup, err)
	}
	if _, err := r.db.ExecContext(ctx, `UPDATE slot_leaves SET superseded_at = NULL WHERE id = $1`, id); err == nil {
		t.Error("superseded_at cleared")
	}
	if _, err := r.db.ExecContext(ctx, `UPDATE slot_leaves SET superseded_at = superseded_at + 1 WHERE id = $1`, id); err == nil {
		t.Error("superseded_at moved once set")
	}
	// A site that is not the hub does not write the custodian.
	if err := r.SetSite(ctx, "site_b"); err != nil {
		t.Fatal(err)
	}
	if _, err := r.db.ExecContext(ctx, `UPDATE slot_leaves SET issued_for_custodian = 'c-other' WHERE id = $1`, id); err == nil {
		t.Error("custodian written at a site that is not the hub")
	}
}

// A registry from before the class: each site numbered its own leaves, so
// the same number names a different leaf at each site. With a site name the
// number is kept behind the site's name; a portal at one site keeps it as it
// is.
func TestSlotLeafNumbersFromBeforeTheClassStayDistinctPerSite(t *testing.T) {
	ctx := context.Background()
	for _, tc := range []struct{ site, want string }{{"site_a", "site_a:1"}, {"", "1"}} {
		dsn := pgtest.DSN(t)
		db, err := pgstore.Open(ctx, dsn)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = db.Close() })
		before := firstSlotLeavesClassVersion - 1
		if err := pgstore.Migrate(ctx, db, Migrations[:before]); err != nil {
			t.Fatal(err)
		}
		if tc.site != "" {
			if _, err := db.ExecContext(ctx, `INSERT INTO portal_site (singleton, site, set_at) VALUES (true, $1, 1)`, tc.site); err != nil {
				t.Fatal(err)
			}
		}
		if _, err := db.ExecContext(ctx, `INSERT INTO slot_leaves (slot_id, generation, serial, not_before, not_after, issued_at) VALUES ('s', 1, 'ef03', 1, 2, 1)`); err != nil {
			t.Fatal(err)
		}
		r, err := Open(dsn)
		if err != nil {
			t.Fatalf("site %q: open: %v", tc.site, err)
		}
		var id string
		if err := r.db.Get(&id, `SELECT id FROM slot_leaves WHERE serial = 'ef03'`); err != nil {
			t.Fatal(err)
		}
		_ = r.Close()
		if id != tc.want {
			t.Errorf("site %q: the existing leaf's id is %q, want %q", tc.site, id, tc.want)
		}
	}
}
