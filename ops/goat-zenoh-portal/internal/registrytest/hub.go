package registrytest

import (
	"database/sql"
	"os"
	"path/filepath"
	"runtime"
	"testing"

	_ "github.com/jackc/pgx/v5/stdlib" // the pgx driver for database/sql
)

// InstallHub does what the goat-zenoh-portal-store role does as the database
// superuser (tasks/hub-record.yml): installs installer/hub.sql into the
// database at dsn and writes its one row, hub and epoch ("" for none; no row
// at all when hub is "").
func InstallHub(t testing.TB, dsn, hub, epoch string) {
	t.Helper()
	_, here, _, ok := runtime.Caller(0)
	if !ok {
		t.Fatal("registrytest: cannot find its own source")
	}
	ddl, err := os.ReadFile(filepath.Join(filepath.Dir(here), "..", "..", "installer", "hub.sql"))
	if err != nil {
		t.Fatal(err)
	}
	db, err := sql.Open("pgx", dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = db.Close() }()
	if _, err := db.Exec(string(ddl)); err != nil {
		t.Fatalf("install hub.sql: %v", err)
	}
	if _, err := db.Exec(`DELETE FROM goat_installer.hub`); err != nil {
		t.Fatal(err)
	}
	if hub != "" {
		if _, err := db.Exec(`INSERT INTO goat_installer.hub (site, epoch) VALUES ($1, nullif($2, ''))`, hub, epoch); err != nil {
			t.Fatal(err)
		}
	}
}
