package registry_test

// The store refuses a write to a slot at a site that does not own it (gate
// row I6; design island-mode-write-inventory.md §11): a claim of a slot in
// another site's range (inventory row P1), a slot's identity (inventory row
// P14) and its lifecycle class (inventory row P16) change only at the slot's
// owner site, and a machine affiliation repair runs only at the hub (inventory
// row P13). The site is the stored row and the hub the installer's record:
// no session, database or role setting changes either. One database stands
// for both sites, its site switched with SetSite.

import (
	"context"
	"database/sql"
	"errors"
	"testing"

	"github.com/jackc/pgx/v5/pgconn"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registry"
)

// refusedHere reports whether err is the store's refusal at a site that does
// not own the record (SQLSTATE GP001, or the registry's ErrNotOwnerSite).
func refusedHere(err error) bool {
	if errors.Is(err, registry.ErrNotOwnerSite) {
		return true
	}
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == "GP001"
}

func atSite(t *testing.T, r *registry.Registry, site string) {
	t.Helper()
	if err := r.SetSite(t.Context(), site); err != nil {
		t.Fatal(err)
	}
}

// claimSQL claims the slot at idx $1 the way allocateSlot does.
const claimSQL = `UPDATE slots SET assigned_to = $2, assigned_at = 1, revoked_at = NULL,
  assignment_id = gen_random_uuid()::text WHERE idx = $1`

func assignedTo(t *testing.T, r *registry.Registry, idx int64) string {
	t.Helper()
	var to sql.NullString
	if err := r.DB().GetContext(t.Context(), &to, `SELECT assigned_to FROM slots WHERE idx = $1`, idx); err != nil {
		t.Fatal(err)
	}
	return to.String
}

func slotColumn(t *testing.T, r *registry.Registry, slot, column string) string {
	t.Helper()
	var v sql.NullString
	if err := r.DB().GetContext(t.Context(), &v, `SELECT `+column+` FROM slots WHERE slot_id = $1`, slot); err != nil {
		t.Fatal(err)
	}
	return v.String
}

// Inventory row P1: a site claims only a slot in its own range.
func TestSlotClaimRefusedAtASiteThatDoesNotOwnTheRange(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	ownedSlot(t, r) // ranges site_a:0-1, site_b:2-3; the registry is at site_b

	if _, err := r.DB().ExecContext(ctx, claimSQL, 0, "sys-b-takes-a"); !refusedHere(err) {
		t.Fatalf("site_b claims slot 0 of site_a's range: %v, want the owner-site refusal", err)
	}
	if got := assignedTo(t, r, 0); got != "" {
		t.Fatalf("slot 0 after the refused claim is assigned to %q", got)
	}
	if _, err := r.DB().ExecContext(ctx, claimSQL, 3, "sys-b-own"); err != nil {
		t.Fatalf("site_b claims slot 3 of its own range: %v", err)
	}
	atSite(t, r, "site_a")
	if _, err := r.DB().ExecContext(ctx, claimSQL, 0, "sys-a-own"); err != nil {
		t.Fatalf("site_a claims slot 0 of its own range: %v", err)
	}
	if _, err := r.DB().ExecContext(ctx, claimSQL, 3, "sys-a-takes-b"); !refusedHere(err) {
		t.Fatalf("site_a, the hub, claims slot 3 of site_b's range: %v, want the owner-site refusal", err)
	}
}

// Inventory row P14: a slot's identity changes only at the slot's owner site.
func TestSlotIdentityRefusedAtASiteThatDoesNotOwnTheSlot(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	s := ownedSlot(t, r)
	before := slotColumn(t, r, s.SlotID, "identity_id")

	atSite(t, r, "site_a")
	if err := r.StampSlotIdentity(ctx, s.SlotID, "id-from-a"); !refusedHere(err) {
		t.Fatalf("StampSlotIdentity at site_a for site_b's slot: %v, want the owner-site refusal", err)
	}
	if _, err := r.DB().ExecContext(ctx, `UPDATE slots SET identity_id = 'id-from-a' WHERE slot_id = $1`, s.SlotID); !refusedHere(err) {
		t.Fatalf("a write of identity_id at site_a for site_b's slot: %v, want the owner-site refusal", err)
	}
	if got := slotColumn(t, r, s.SlotID, "identity_id"); got != before {
		t.Fatalf("identity_id after the refusals = %q, want %q", got, before)
	}
	atSite(t, r, "site_b")
	if err := r.StampSlotIdentity(ctx, s.SlotID, "id-from-b"); err != nil {
		t.Fatalf("StampSlotIdentity at site_b, the owner: %v", err)
	}
}

// Inventory row P16: a slot's lifecycle class changes only at the slot's
// owner site.
func TestSlotLifecycleRefusedAtASiteThatDoesNotOwnTheSlot(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	s := ownedSlot(t, r)

	atSite(t, r, "site_a")
	if err := r.SetSlotLifecycleClass(ctx, s.SlotID, "test"); !errors.Is(err, registry.ErrNotOwnerSite) {
		t.Fatalf("SetSlotLifecycleClass at site_a for site_b's slot: %v, want ErrNotOwnerSite", err)
	}
	if got := slotColumn(t, r, s.SlotID, "lifecycle_class"); got != "" {
		t.Fatalf("lifecycle_class after the refusal = %q, want unset", got)
	}
	atSite(t, r, "site_b")
	if err := r.SetSlotLifecycleClass(ctx, s.SlotID, "test"); err != nil {
		t.Fatalf("SetSlotLifecycleClass at site_b, the owner: %v", err)
	}
	if got := slotColumn(t, r, s.SlotID, "lifecycle_class"); got != "test" {
		t.Fatalf("lifecycle_class at the owner = %q, want test", got)
	}
}

// A change that arrives from the owner through replication is taken: Spock's
// apply runs with session_replication_role = replica, where the store's
// ordinary triggers do not fire.
func TestSlotOwnerChangeArrivingByReplicationIsTaken(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	s := ownedSlot(t, r)
	atSite(t, r, "site_a")

	conn, err := r.DB().Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = conn.Close() }()
	if _, err := conn.ExecContext(ctx, `SET session_replication_role = replica`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `UPDATE slots SET lifecycle_class = 'notional' WHERE slot_id = $1`, s.SlotID); err != nil {
		t.Fatalf("the owner's lifecycle change applied at site_a: %v", err)
	}
	if _, err := conn.ExecContext(ctx, claimSQL, 3, "sys-b-replicated"); err != nil {
		t.Fatalf("the owner's claim applied at site_a: %v", err)
	}
	if _, err := conn.ExecContext(ctx, `RESET session_replication_role`); err != nil {
		t.Fatal(err)
	}
	if got := slotColumn(t, r, s.SlotID, "lifecycle_class"); got != "notional" {
		t.Fatalf("lifecycle_class after the applied change = %q, want notional", got)
	}
}

// Inventory row P13: a machine affiliation repair runs only at the hub, its
// grant rows included.
func TestAffiliationRepairRefusedAwayFromTheHub(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	ownedSlot(t, r) // the registry is at site_b; the grants were written at site_a
	if _, err := r.DB().ExecContext(ctx, `UPDATE machine_grants SET affiliation = 'Unit X' WHERE custodian = 'cust-two'`); err != nil {
		t.Fatal(err)
	}
	req := registry.AffiliationRepairRequest{From: []string{"Unit X"}, To: "unit-x", Reason: "Both spellings name one unit"}
	preview, err := r.RepairAffiliations(ctx, req, "", "")
	if err != nil {
		t.Fatalf("preview at site_b: %v", err)
	}
	req.Apply, req.ExpectedRevision = true, preview.Revision
	if _, err := r.RepairAffiliations(ctx, req, "operator", "operator"); !errors.Is(err, registry.ErrNotOwnerSite) {
		t.Fatalf("repair at site_b: %v, want ErrNotOwnerSite", err)
	}
	var aff string
	if err := r.DB().GetContext(ctx, &aff, `SELECT affiliation FROM machine_grants WHERE custodian = 'cust-two'`); err != nil {
		t.Fatal(err)
	}
	if aff != "Unit X" {
		t.Fatalf("grant affiliation after the refused repair = %q, want Unit X", aff)
	}
	atSite(t, r, "site_a")
	if _, err := r.RepairAffiliations(ctx, req, "operator", "operator"); err != nil {
		t.Fatalf("repair at site_a, the hub: %v", err)
	}
}

// No session, database or role setting moves the site or the hub the
// refusals read: each is set to name the owner and the hub, and each refusal
// still holds.
func TestSlotOwnerRefusalsTakeNoSetting(t *testing.T) {
	r, dsn := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	s := ownedSlot(t, r) // site_b owns s; the hub is site_a
	settings := map[string]string{
		"portal.site":            "site_b",
		"portal.enrolment_write": "on",
		"goat.hub_site":          "site_b",
		"goat.hub_epoch":         testEpoch,
		"portal.hub_site":        "site_b",
		"goat.site":              "site_b",
	}
	var dbname string
	if err := r.DB().GetContext(ctx, &dbname, `SELECT current_database()`); err != nil {
		t.Fatal(err)
	}

	// The writes the store refuses here: at site_a for site_b's slot, and at
	// site_b for the hub's repair of a grant.
	check := func(t *testing.T, how string, exec func(ctx context.Context, q string, args ...any) error) {
		t.Helper()
		atSite(t, r, "site_a")
		if err := exec(ctx, `UPDATE slots SET lifecycle_class = 'test' WHERE slot_id = $1`, s.SlotID); !refusedHere(err) {
			t.Errorf("%s: lifecycle at site_a for site_b's slot: %v, want the owner-site refusal", how, err)
		}
		if err := exec(ctx, `UPDATE slots SET identity_id = 'id-x' WHERE slot_id = $1`, s.SlotID); !refusedHere(err) {
			t.Errorf("%s: identity at site_a for site_b's slot: %v, want the owner-site refusal", how, err)
		}
		if err := exec(ctx, claimSQL, 3, "sys-a-takes-b"); !refusedHere(err) {
			t.Errorf("%s: claim at site_a of site_b's slot 3: %v, want the owner-site refusal", how, err)
		}
		atSite(t, r, "site_b")
		if err := exec(ctx, `SELECT portal_repair_grant_affiliation('cust-two', 'unit-x', 'unit-y')`); !refusedHere(err) {
			t.Errorf("%s: grant affiliation repair at site_b: %v, want the hub-only refusal", how, err)
		}
	}

	t.Run("session SET", func(t *testing.T) {
		conn, err := r.DB().Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer func() { _ = conn.Close() }()
		for k, v := range settings {
			if _, err := conn.ExecContext(ctx, `SELECT set_config($1, $2, false)`, k, v); err != nil {
				t.Fatal(err)
			}
		}
		check(t, "SET", func(ctx context.Context, q string, args ...any) error {
			_, err := conn.ExecContext(ctx, q, args...)
			return err
		})
	})

	for _, scope := range []string{"DATABASE", "ROLE"} {
		t.Run("ALTER "+scope+" SET", func(t *testing.T) {
			target := `DATABASE "` + dbname + `"`
			if scope == "ROLE" {
				target = `ROLE CURRENT_USER IN DATABASE "` + dbname + `"`
			}
			for k, v := range settings {
				if _, err := r.DB().ExecContext(ctx, `ALTER `+target+` SET "`+k+`" = '`+v+`'`); err != nil {
					t.Fatal(err)
				}
			}
			t.Cleanup(func() {
				_, _ = r.DB().ExecContext(context.WithoutCancel(ctx), `ALTER `+target+` RESET ALL`)
			})
			// A new session reads the defaults just set.
			fresh, err := sql.Open("pgx", dsn)
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = fresh.Close() }()
			var got string
			if err := fresh.QueryRowContext(ctx, `SELECT current_setting('goat.hub_site', true)`).Scan(&got); err != nil || got != "site_b" {
				t.Fatalf("the new session does not see the %s setting: %q, %v", scope, got, err)
			}
			check(t, "ALTER "+scope, func(ctx context.Context, q string, args ...any) error {
				_, err := fresh.ExecContext(ctx, q, args...)
				return err
			})
		})
	}
}
