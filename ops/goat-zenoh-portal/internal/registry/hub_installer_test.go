package registry_test

// The portal reads the hub and the hub epoch only from the record the
// installer keeps (installer/hub.sql, schema version 11): no session or
// server setting a database login can make changes which site the registry
// treats as the hub, and that login can neither read nor change the record.

import (
	"database/sql"
	"errors"
	"fmt"
	"net/url"
	"strings"
	"testing"

	_ "github.com/jackc/pgx/v5/stdlib"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registry"
	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registrytest"
)

const otherEpoch = "0123456789abcdef0123456789abcdef"

// withOptions returns dsn with a libpq options string, as PGOPTIONS sets it.
func withOptions(t *testing.T, dsn, options string) string {
	t.Helper()
	u, err := url.Parse(dsn)
	if err != nil {
		t.Fatal(err)
	}
	q := u.Query()
	q.Set("options", options)
	// pgx reads a "+" in the query literally, so spaces go as %20.
	u.RawQuery = strings.ReplaceAll(q.Encode(), "+", "%20")
	return u.String()
}

func dbName(t *testing.T, db *sql.DB) string {
	t.Helper()
	var name string
	if err := db.QueryRowContext(t.Context(), `SELECT current_database()`).Scan(&name); err != nil {
		t.Fatal(err)
	}
	return `"` + strings.ReplaceAll(name, `"`, `""`) + `"`
}

// hubAsSeenBy opens dsn afresh and reports the hub and epoch the registry's
// checks read, and whether a slot range written at site_b is refused.
func hubAsSeenBy(t *testing.T, dsn string, session string) (hub, epoch string, refused bool) {
	t.Helper()
	db, err := sql.Open("pgx", dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = db.Close() }()
	conn, err := db.Conn(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = conn.Close() }()
	if session != "" {
		if _, err := conn.ExecContext(t.Context(), session); err != nil {
			t.Fatalf("%s: %v", session, err)
		}
	}
	if err := conn.QueryRowContext(t.Context(),
		`SELECT coalesce(portal_hub_site(), ''), coalesce(portal_hub_epoch(), '')`).Scan(&hub, &epoch); err != nil {
		t.Fatal(err)
	}
	_, err = conn.ExecContext(t.Context(), `INSERT INTO slot_ranges (site, lo, hi) VALUES ('site_b', 900, 901)`)
	if err == nil {
		_, _ = conn.ExecContext(t.Context(), `DELETE FROM slot_ranges WHERE site = 'site_b' AND lo = 900`)
	}
	return hub, epoch, err != nil && strings.Contains(err.Error(), "written only at the hub")
}

func TestHubSettingsDoNotMoveTheHub(t *testing.T) {
	r, dsn := openWithHub(t, "site_a")
	if err := r.SetSite(t.Context(), "site_b"); err != nil {
		t.Fatal(err)
	}
	admin, err := sql.Open("pgx", dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = admin.Close() }()
	name := dbName(t, admin)
	claim := fmt.Sprintf("goat.hub_site = 'site_b'; SET goat.hub_epoch = '%s'", otherEpoch)

	check := func(how, dsn, session string) {
		t.Helper()
		hub, epoch, refused := hubAsSeenBy(t, dsn, session)
		if hub != "site_a" || epoch != "" || !refused {
			t.Errorf("%s: the registry reads hub %q, epoch %q, site_b range refused %v; want site_a, none, refused",
				how, hub, epoch, refused)
		}
	}
	check("no setting", dsn, "")
	check("SET in the session", dsn, "SET "+claim)
	check("set_config in the session", dsn,
		fmt.Sprintf("SELECT set_config('goat.hub_site', 'site_b', false), set_config('goat.hub_epoch', '%s', false)", otherEpoch))
	check("PGOPTIONS", withOptions(t, dsn, "-c goat.hub_site=site_b -c goat.hub_epoch="+otherEpoch), "")

	for _, alter := range []string{
		"ALTER ROLE CURRENT_USER IN DATABASE " + name + " SET ",
		"ALTER DATABASE " + name + " SET ",
	} {
		if _, err := admin.ExecContext(t.Context(), alter+"goat.hub_site = 'site_b'"); err != nil {
			t.Fatal(err)
		}
		if _, err := admin.ExecContext(t.Context(), alter+"goat.hub_epoch = '"+otherEpoch+"'"); err != nil {
			t.Fatal(err)
		}
		check(strings.Fields(alter)[0]+" "+strings.Fields(alter)[1], dsn, "")
		reset := strings.Replace(alter, " SET ", " RESET ", 1)
		_, _ = admin.ExecContext(t.Context(), reset+"goat.hub_site")
		_, _ = admin.ExecContext(t.Context(), reset+"goat.hub_epoch")
	}

	// The portal's own start check reads the same record.
	r2, err := registry.Open(withOptions(t, dsn, "-c goat.hub_site=site_b"))
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = r2.Close() }()
	if err := r2.RequireHub(t.Context(), "site_b"); !errors.Is(err, registry.ErrHubMismatch) {
		t.Fatalf("GOAT_HUB_SITE site_b with goat.hub_site=site_b in the connection: %v, want ErrHubMismatch", err)
	}
	if err := r2.ApplySlotRanges(t.Context(), mustRanges(t, "site_a:0-1,site_b:2-3"), "site_b", "site_b"); !errors.Is(err, registry.ErrNotOwnerSite) {
		t.Fatalf("site_b writing ranges with goat.hub_site=site_b in the connection: %v, want ErrNotOwnerSite", err)
	}
}

func TestHubEpochIsReadOnlyFromTheRecord(t *testing.T) {
	_, dsn := openWithHubEpoch(t, "site_a", testEpoch)
	_, epoch, _ := hubAsSeenBy(t, dsn, "SET goat.hub_epoch = '"+otherEpoch+"'")
	if epoch != testEpoch {
		t.Fatalf("epoch with another one SET in the session: %q, want the recorded %q", epoch, testEpoch)
	}
}

func TestNoHubWithoutTheInstaller(t *testing.T) {
	// A database the installer has not run on names no hub, whatever the
	// session sets; a single-site portal does not need one.
	dsn := registrytest.DSN(t)
	r, err := registry.Open(withOptions(t, dsn, "-c goat.hub_site=site_a"))
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = r.Close() }()
	if got, err := r.HubSite(t.Context()); err != nil || got != "" {
		t.Fatalf("hub with no installer record: %q, %v; want none", got, err)
	}
	if err := r.RequireHub(t.Context(), "site_a"); !errors.Is(err, registry.ErrHubUnset) {
		t.Fatalf("no installer record: %v, want ErrHubUnset", err)
	}
	if err := r.RequireHub(t.Context(), ""); err != nil {
		t.Fatalf("a single-site portal: %v", err)
	}
}

func TestThePortalLoginCannotChangeTheRecord(t *testing.T) {
	_, dsn := openWithHubEpoch(t, "site_a", testEpoch)
	admin, err := sql.Open("pgx", dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = admin.Close() }()
	name := dbName(t, admin)
	var login string
	if err := admin.QueryRowContext(t.Context(), `SELECT 'portal_t_' || substr(md5(random()::text), 1, 10)`).Scan(&login); err != nil {
		t.Fatal(err)
	}
	// The portal's login owns its database, as goat-zenoh-portal-store makes it.
	for _, s := range []string{
		`CREATE ROLE ` + login + ` LOGIN PASSWORD 'portal-test'`,
		`ALTER DATABASE ` + name + ` OWNER TO ` + login,
	} {
		if _, err := admin.ExecContext(t.Context(), s); err != nil {
			t.Fatal(err)
		}
	}
	t.Cleanup(func() {
		_, _ = admin.ExecContext(t.Context(), `ALTER DATABASE `+name+` OWNER TO CURRENT_USER`)
		_, _ = admin.ExecContext(t.Context(), `DROP ROLE IF EXISTS `+login)
	})
	u, err := url.Parse(dsn)
	if err != nil {
		t.Fatal(err)
	}
	u.User = url.UserPassword(login, "portal-test")
	db, err := sql.Open("pgx", u.String())
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = db.Close() }()

	var hub, epoch string
	if err := db.QueryRowContext(t.Context(),
		`SELECT coalesce(portal_hub_site(), ''), coalesce(portal_hub_epoch(), '')`).Scan(&hub, &epoch); err != nil {
		t.Fatalf("the portal login reading the hub: %v", err)
	}
	if hub != "site_a" || epoch != testEpoch {
		t.Fatalf("the portal login reads hub %q epoch %q, want site_a and the recorded epoch", hub, epoch)
	}
	for _, s := range []string{
		`SELECT * FROM goat_installer.hub`,
		`INSERT INTO goat_installer.hub (site) VALUES ('site_b')`,
		`UPDATE goat_installer.hub SET site = 'site_b'`,
		`DELETE FROM goat_installer.hub`,
		`TRUNCATE goat_installer.hub`,
		`DROP TABLE goat_installer.hub`,
		`DROP SCHEMA goat_installer CASCADE`,
		`ALTER TABLE goat_installer.hub OWNER TO ` + login,
		`CREATE OR REPLACE FUNCTION goat_installer.hub_site() RETURNS text LANGUAGE sql AS $$ SELECT 'site_b' $$`,
		`CREATE FUNCTION goat_installer.hub_site_b() RETURNS text LANGUAGE sql AS $$ SELECT 'site_b' $$`,
	} {
		if _, err := db.ExecContext(t.Context(), s); err == nil {
			t.Errorf("the portal login ran %q", s)
		}
	}
	if err := admin.QueryRowContext(t.Context(), `SELECT site FROM goat_installer.hub`).Scan(&hub); err != nil || hub != "site_a" {
		t.Fatalf("the record after the portal login's attempts: %q, %v; want site_a", hub, err)
	}
}
