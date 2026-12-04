package registry_test

// The site is the name the installer records at this site (installer/hub.sql,
// goat_installer.site; registry schema version 13): the portal's own row
// takes it, a write of another name to that row is not read, and a start
// with another GOAT_SITE is refused. Each site here is its own database, as
// in a deployment.

import (
	"context"
	"database/sql"
	"errors"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registry"
	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registrytest"
)

// openSite opens a registry whose installer records site as this site's name
// and site_a as the hub, with the site and the hub set as a start sets them.
func openSite(t *testing.T, site string) (*registry.Registry, string) {
	t.Helper()
	dsn := registrytest.DSN(t)
	registrytest.InstallHub(t, dsn, "site_a", testEpoch, "")
	registrytest.InstallSite(t, dsn, site, "")
	r, err := registry.Open(dsn)
	if err != nil {
		t.Fatalf("open: %v", err)
	}
	t.Cleanup(func() { _ = r.Close() })
	ctx := t.Context()
	if err := r.SetSite(ctx, site); err != nil {
		t.Fatalf("SetSite(%s) at %s: %v", site, site, err)
	}
	if err := r.SetHub(ctx, "site_a"); err != nil {
		t.Fatal(err)
	}
	return r, dsn
}

func TestSiteIsTheInstallersName(t *testing.T) {
	ra, _ := openSite(t, "site_a")
	rb, _ := openSite(t, "site_b")
	ctx := t.Context()
	for _, c := range []struct {
		r    *registry.Registry
		want string
	}{{ra, "site_a"}, {rb, "site_b"}} {
		if got, err := c.r.Site(ctx); err != nil || got != c.want {
			t.Fatalf("Site() = %q, %v; want %q", got, err, c.want)
		}
	}
	if err := ra.SetSite(ctx, "site_b"); !errors.Is(err, registry.ErrSiteNotInstalled) {
		t.Fatalf("SetSite(site_b) where the installer records site_a: %v, want ErrSiteNotInstalled", err)
	}
	if _, err := ra.DB().ExecContext(ctx, `UPDATE portal_site SET site = 'site_b'`); err != nil {
		t.Fatalf("rename the site row: %v", err)
	}
	if got, err := ra.Site(ctx); err != nil || got != "site_a" {
		t.Fatalf("after the site row was renamed, Site() = %q, %v; want site_a", got, err)
	}
}

// A rename of the site row changes no owner check: at site_a, site_b's slot
// stays site_b's.
func TestSiteRenameChangesNoOwnerCheck(t *testing.T) {
	ra, dsn := openSite(t, "site_a")
	ctx := t.Context()
	if _, err := ra.InitializeSlotPool(ctx, "site-from-installer", 4); err != nil {
		t.Fatal(err)
	}
	if err := ra.ApplySlotRanges(ctx, mustRanges(t, "site_a:0-1,site_b:2-3"), "site_a", "site_a"); err != nil {
		t.Fatal(err)
	}
	var anchor string
	if err := ra.DB().GetContext(ctx, &anchor, `SELECT slot_id FROM slots WHERE idx = 2`); err != nil {
		t.Fatal(err)
	}
	if _, err := ra.DB().ExecContext(ctx, `UPDATE portal_site SET site = 'site_b'`); err != nil {
		t.Fatalf("rename the site row: %v", err)
	}
	if _, err := ra.DB().ExecContext(ctx, `UPDATE slots SET lifecycle_class = 'test' WHERE slot_id = $1`, anchor); !refusedHere(err) {
		t.Fatalf("lifecycle of site_b's slot at site_a after a rename: %v, want the owner-site refusal", err)
	}

	// Nor does a setting, at the session, the database or the role.
	var dbname string
	if err := ra.DB().GetContext(ctx, &dbname, `SELECT current_database()`); err != nil {
		t.Fatal(err)
	}
	for _, target := range []string{`DATABASE "` + dbname + `"`, `ROLE CURRENT_USER IN DATABASE "` + dbname + `"`} {
		if _, err := ra.DB().ExecContext(ctx, `ALTER `+target+` SET "portal.site" = 'site_b'`); err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _, _ = ra.DB().ExecContext(context.WithoutCancel(ctx), `ALTER `+target+` RESET ALL`) })
	}
	fresh, err := sql.Open("pgx", dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = fresh.Close() }()
	conn, err := fresh.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = conn.Close() }()
	var seen, got string
	if err := conn.QueryRowContext(ctx, `SELECT current_setting('portal.site', true)`).Scan(&seen); err != nil || seen != "site_b" {
		t.Fatalf("the new session does not see the database and role setting: %q, %v", seen, err)
	}
	if _, err := conn.ExecContext(ctx, `SET portal.site = 'site_b'`); err != nil {
		t.Fatal(err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT portal_site()`).Scan(&got); err != nil || got != "site_a" {
		t.Fatalf("portal_site() under settings = %q, %v; want site_a", got, err)
	}
}

// A database the installer recorded no site name for keeps its own row, as
// before (a portal at one site, and the tests that switch sites).
func TestSiteWithNoInstallerRecordIsTheRow(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	atSite(t, r, "site_b")
	if got, err := r.Site(ctx); err != nil || got != "site_b" {
		t.Fatalf("Site() = %q, %v; want site_b", got, err)
	}
}
