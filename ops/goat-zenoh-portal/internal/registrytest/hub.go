package registrytest

import (
	"database/sql"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	_ "github.com/jackc/pgx/v5/stdlib" // the pgx driver for database/sql
)

// InstallHub does what the goat-zenoh-portal-store role does as the database
// superuser (tasks/hub-record.yml): installs installer/hub.sql into the
// database at dsn, writes its one row, hub and epoch ("" for none; no row at
// all when hub is ""), and lets login ("" for none) call the readers.
func InstallHub(t testing.TB, dsn, hub, epoch, login string) {
	t.Helper()
	if err := ApplyHub(t, dsn, hub, epoch, login); err != nil {
		t.Fatal(err)
	}
}

// ApplyHub is InstallHub returning the installer's error.
func ApplyHub(t testing.TB, dsn, hub, epoch, login string) error {
	t.Helper()
	_, here, _, ok := runtime.Caller(0)
	if !ok {
		return fmt.Errorf("registrytest: cannot find its own source")
	}
	ddl, err := os.ReadFile(filepath.Join(filepath.Dir(here), "..", "..", "installer", "hub.sql"))
	if err != nil {
		return err
	}
	db, err := sql.Open("pgx", dsn)
	if err != nil {
		return err
	}
	defer func() { _ = db.Close() }()
	if _, err := db.Exec(string(ddl)); err != nil {
		return fmt.Errorf("install hub.sql: %w", err)
	}
	if _, err := db.Exec(`DELETE FROM goat_installer.hub`); err != nil {
		return err
	}
	if hub != "" {
		if _, err := db.Exec(`INSERT INTO goat_installer.hub (site, epoch) VALUES ($1, nullif($2, ''))`, hub, epoch); err != nil {
			return err
		}
	}
	if login != "" {
		q := `"` + strings.ReplaceAll(login, `"`, `""`) + `"`
		if _, err := db.Exec(`GRANT USAGE ON SCHEMA goat_installer TO ` + q +
			`; GRANT EXECUTE ON FUNCTION goat_installer.hub_site(), goat_installer.hub_epoch() TO ` + q); err != nil {
			return err
		}
	}
	return nil
}
