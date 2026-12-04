package onboardstore

import (
	"context"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

// The boot backfill (inventory C30) recovers org_source once per goatnet, at
// the hub: a console at another site opens the store and leaves a legacy
// proposal as it was, the hub's Open fills it in, and a single-site console
// still fills it in as before. Two sites that start while cut off would
// otherwise both rewrite the row, and heal would resolve the two updates
// against each other.
func TestBootBackfillRunsOnlyAtTheHub(t *testing.T) {
	legacy := func(t *testing.T, s *Store) string {
		t.Helper()
		ctx := context.Background()
		p := &Proposal{Sponsor: "op", Env: "zagros", Handle: "legacy", Email: "legacy@example.org", ManifestJSON: "{}", Status: ProposalProposed}
		if err := s.CreateProposal(ctx, p); err != nil {
			t.Fatalf("create: %v", err)
		}
		// The proposal as a console older than org_source left it, and the
		// invite it came from, whose sponsor pinned an org.
		if _, err := s.db.ExecContext(ctx, `UPDATE onboard_proposals SET org_source = '' WHERE id = $1`, p.ID); err != nil {
			t.Fatal(err)
		}
		if _, err := s.db.ExecContext(ctx, `INSERT INTO onboard_invites
			(id, created_at, sponsor, env, token_hash, prebound_json, expires_at, status, consumed_at, proposal_id)
			VALUES ('inv-legacy', 1, 'op', 'zagros', 'hash', '{"org": "legacy-org"}', 2, 'submitted', 1, $1)`, p.ID); err != nil {
			t.Fatalf("seed the invite: %v", err)
		}
		return p.ID
	}
	source := func(t *testing.T, s *Store, id string) string {
		t.Helper()
		var got string
		if err := s.db.GetContext(context.Background(), &got, `SELECT org_source FROM onboard_proposals WHERE id = $1`, id); err != nil {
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
		id := legacy(t, s)
		_ = s.Close()
		s2, err := Open(dsn)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = s2.Close() })
		if got := source(t, s2, id); got != OrgSourceSponsor {
			t.Fatalf("single-site Open: org_source = %q, want %q", got, OrgSourceSponsor)
		}
	})

	t.Run("goatnet", func(t *testing.T) {
		dsn := pgtest.DSN(t)
		id := legacy(t, openAt(t, dsn, siteOther))
		if got := source(t, openAt(t, dsn, siteOther), id); got != "" {
			t.Fatalf("Open at a site that is not the hub rewrote the legacy proposal: org_source = %q, want empty", got)
		}
		if got := source(t, openAt(t, dsn, siteHub), id); got != OrgSourceSponsor {
			t.Fatalf("Open at the hub: org_source = %q, want %q", got, OrgSourceSponsor)
		}
	})
}
