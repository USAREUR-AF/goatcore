package main

import (
	"bytes"
	"context"
	"strings"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/siteid"
)

// backfill-owner-site runs at the hub and nowhere else. The refusals are
// decided from the environment alone, before any database is opened.
func TestBackfillOwnerSiteRefusals(t *testing.T) {
	for _, tc := range []struct {
		name, site, hub, want string
	}{
		{"no site configured", "", "", "no site is configured"},
		{"only the site set", "site_b", "", "GOAT_HUB_SITE"},
		{"not the hub", "site_b", "site_a", "run it at the hub"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			t.Setenv(siteid.EnvSite, tc.site)
			t.Setenv(siteid.EnvHub, tc.hub)
			var out, errOut bytes.Buffer
			// The DSN points nowhere: a refusal must not need the database.
			code := run(context.Background(), []string{"backfill-owner-site", "--onboard-dsn", "postgres://127.0.0.1:1/none"}, &out, &errOut)
			if code != 2 || !strings.Contains(errOut.String(), tc.want) || out.Len() != 0 {
				t.Fatalf("exit %d, stderr %q, stdout %q; want exit 2 and stderr containing %q", code, errOut.String(), out.String(), tc.want)
			}
		})
	}
}

func TestBackfillOwnerSiteAtHub(t *testing.T) {
	dsn := pgtest.DSN(t)
	ctx := context.Background()
	single, err := onboardstore.Open(dsn)
	if err != nil {
		t.Fatal(err)
	}
	p := &onboardstore.Proposal{Sponsor: "op", Env: "zagros", Handle: "older", Email: "older@example.org", ManifestJSON: "{}"}
	if err := single.CreateProposal(ctx, p); err != nil {
		t.Fatal(err)
	}
	_ = single.Close()

	t.Setenv(siteid.EnvSite, "site_a")
	t.Setenv(siteid.EnvHub, "site_a")
	var out, errOut bytes.Buffer
	if code := run(ctx, []string{"backfill-owner-site", "--onboard-dsn", dsn}, &out, &errOut); code != 0 {
		t.Fatalf("exit %d, stderr %q", code, errOut.String())
	}
	if !strings.Contains(out.String(), "onboard_proposals\towner_site = site_a on 1 row(s)") {
		t.Fatalf("report = %q, want one proposal named for site_a", out.String())
	}
	hub, err := onboardstore.Open(dsn, onboardstore.WithSite(siteid.Identity{Site: "site_a", Hub: "site_a"}))
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = hub.Close() }()
	got, err := hub.GetProposal(ctx, p.ID)
	if err != nil || got.OwnerSite != "site_a" {
		t.Fatalf("owner after the backfill = %+v, %v; want site_a", got, err)
	}
}
