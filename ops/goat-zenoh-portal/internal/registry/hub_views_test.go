package registry_test

// Every site records the hub it was given in portal_hub_views, a replicated
// table. A portal does not start when the site it names as hub records a
// different hub; while any two sites' hubs differ, no site changes a record
// with no owner. One database stands for the sites here, its site switched
// with SetSite; another site's row is written as Spock's apply writes it
// (session_replication_role = replica, which fires no ordinary trigger).

import (
	"errors"
	"testing"

	"github.com/jackc/pgx/v5/pgconn"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registry"
)

// putView writes site's row of portal_hub_views as a replicated row arrives.
func putView(t *testing.T, r *registry.Registry, site, hub string) {
	t.Helper()
	tx, err := r.DB().BeginTxx(t.Context(), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = tx.Rollback() }()
	if _, err := tx.ExecContext(t.Context(), `SET LOCAL session_replication_role = replica`); err != nil {
		t.Fatal(err)
	}
	if _, err := tx.ExecContext(t.Context(),
		`INSERT INTO portal_hub_views (site, hub, set_at) VALUES ($1, $2, 1)
		 ON CONFLICT (site) DO UPDATE SET hub = EXCLUDED.hub`, site, hub); err != nil {
		t.Fatal(err)
	}
	if err := tx.Commit(); err != nil {
		t.Fatal(err)
	}
}

func TestAPortalWhoseHubRecordsAnotherHubDoesNotStart(t *testing.T) {
	r := open(t)
	ctx := t.Context()
	putView(t, r, "site_a", "site_c")
	if err := r.SetSite(ctx, "site_b"); err != nil {
		t.Fatal(err)
	}
	if err := r.SetHub(ctx, "site_a"); !errors.Is(err, registry.ErrHubDisagrees) {
		t.Fatalf("site_b given hub site_a, which records site_c: %v, want ErrHubDisagrees", err)
	}
	// The hub records itself: site_b starts.
	putView(t, r, "site_a", "site_a")
	if err := r.SetHub(ctx, "site_a"); err != nil {
		t.Fatalf("site_b given hub site_a, which records site_a: %v", err)
	}
	views, err := r.HubViews(ctx)
	if err != nil || views["site_b"] != "site_a" || views["site_a"] != "site_a" {
		t.Fatalf("hub views = %v, %v", views, err)
	}
}

// Two sites that each name themselves the hub would each own every record
// with no owner; while their rows differ, neither does.
func TestNoSiteOwnsAnOwnerlessRecordWhileTheHubsDiffer(t *testing.T) {
	r := open(t)
	ctx := t.Context()
	if _, err := r.InitializeSlotPool(ctx, "views", 3); err != nil {
		t.Fatal(err)
	}
	slot := registry.SlotAnchor("views", 2) // outside every range below: the hub's
	ranges, err := registry.ParseSlotRanges("site_a:0-0,site_b:1-1")
	if err != nil {
		t.Fatal(err)
	}
	if err := r.EnsureSlotRanges(ctx, ranges); err != nil {
		t.Fatal(err)
	}
	if err := r.SetSite(ctx, "site_a"); err != nil {
		t.Fatal(err)
	}
	if err := r.SetHub(ctx, "site_a"); err != nil {
		t.Fatal(err)
	}
	if err := r.RequireSlotOwner(ctx, slot); err != nil {
		t.Fatalf("the hub, every site agreeing: %v", err)
	}
	putView(t, r, "site_b", "site_b")
	if err := r.RequireSlotOwner(ctx, slot); !errors.Is(err, registry.ErrNotOwnerSite) {
		t.Fatalf("site_a while site_b names itself the hub: %v, want ErrNotOwnerSite", err)
	}
	putView(t, r, "site_b", "site_a")
	if err := r.RequireSlotOwner(ctx, slot); err != nil {
		t.Fatalf("the hub, once every site agrees again: %v", err)
	}
}

// A site writes only its own row.
func TestASiteWritesOnlyItsOwnHubView(t *testing.T) {
	r := open(t)
	ctx := t.Context()
	if err := r.SetSite(ctx, "site_b"); err != nil {
		t.Fatal(err)
	}
	_, err := r.DB().ExecContext(ctx,
		`INSERT INTO portal_hub_views (site, hub, set_at) VALUES ('site_a', 'site_b', 1)`)
	if !isPgCode(err, "GP001") {
		t.Fatalf("site_b writing site_a's hub view: %v, want GP001", err)
	}
}

func isPgCode(err error, code string) bool {
	var pgErr *pgconn.PgError
	return errors.As(err, &pgErr) && pgErr.Code == code
}
