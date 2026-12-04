package orgstore

import (
	"context"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

// The boot backfills (inventory C37) rewrite orgs once per goatnet, at the hub:
// a console at another site opens the registry and leaves a legacy org as it
// was, the hub's Open rewrites it, and a single-site console still rewrites it
// as before. Two sites that start while cut off would otherwise both rewrite
// the row, and heal would resolve the two updates against each other.
func TestBootBackfillsRunOnlyAtTheHub(t *testing.T) {
	legacy := func(t *testing.T, s *Store) {
		t.Helper()
		if _, err := s.db.ExecContext(context.Background(),
			`INSERT INTO orgs (id, kind, nation, created_at) VALUES ('legacy-org', 'vendor', 'US', 1)`); err != nil {
			t.Fatalf("seed a legacy org: %v", err)
		}
	}
	facts := func(t *testing.T, s *Store) string {
		t.Helper()
		var got string
		if err := s.db.GetContext(context.Background(), &got,
			`SELECT sector || ' ' || nation FROM orgs WHERE id = 'legacy-org'`); err != nil {
			t.Fatal(err)
		}
		return got
	}

	t.Run("single-site", func(t *testing.T) {
		dsn := pgtest.DSN(t)
		s, err := Open(dsn)
		if err != nil {
			t.Fatal(err)
		}
		legacy(t, s)
		_ = s.Close()
		s2, err := Open(dsn)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = s2.Close() })
		if got := facts(t, s2); got != "commercial USA" {
			t.Fatalf("single-site Open: sector and nation = %q, want %q", got, "commercial USA")
		}
	})

	t.Run("goatnet", func(t *testing.T) {
		dsn := pgtest.DSN(t)
		first := openAt(t, dsn, siteOther)
		legacy(t, first)
		b := openAt(t, dsn, siteOther)
		if got := facts(t, b); got != " US" {
			t.Fatalf("Open at a site that is not the hub rewrote the legacy org: sector and nation = %q, want %q", got, " US")
		}
		a := openAt(t, dsn, siteHub)
		if got := facts(t, a); got != "commercial USA" {
			t.Fatalf("Open at the hub: sector and nation = %q, want %q", got, "commercial USA")
		}
	})
}
