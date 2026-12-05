package registry_test

// The hub's resolution of an org prefix collision (registry schema version 21,
// design island-mode-multi-writer.md §5.1 "Resolution queue", inventory P2):
// the losing org's owner removes its row with portal_delete_vendor_row, then
// the kept org's owner re-issues its row with portal_resave_vendor.

import (
	"strings"
	"testing"
)

func TestDeleteVendorRowKeepsThePrefixRowsAndRemovesItsKeys(t *testing.T) {
	r := openQueue(t)
	ctx := t.Context()
	db := r.DB()
	var lost string
	if err := db.GetContext(ctx, &lost,
		`INSERT INTO vendors (prefix, display_name, created_at) VALUES ('hx-lost', 'registered at b', 1) RETURNING id`); err != nil {
		t.Fatal(err)
	}
	for _, q := range []string{
		`INSERT INTO topics (vendor_prefix, key_pattern, format, created_at) VALUES ('hx-lost', 'hx-lost/a/**', 'json', 1)`,
		`INSERT INTO vendor_api_keys (vendor_id, api_key_sha256, created_at) VALUES ('` + lost + `', 'd-lost', 1)`,
	} {
		if _, err := db.ExecContext(ctx, q); err != nil {
			t.Fatalf("%s: %v", q, err)
		}
	}

	var n int
	if err := db.GetContext(ctx, &n, `SELECT portal_delete_vendor_row($1)`, lost); err != nil {
		t.Fatal(err)
	}
	if n != 2 {
		t.Fatalf("rows removed = %d, want 2 (the org row and its one key)", n)
	}
	var orgs, topics, keys int
	if err := db.GetContext(ctx, &orgs, `SELECT count(*) FROM vendors WHERE prefix = 'hx-lost'`); err != nil {
		t.Fatal(err)
	}
	if err := db.GetContext(ctx, &topics, `SELECT count(*) FROM topics WHERE vendor_prefix = 'hx-lost'`); err != nil {
		t.Fatal(err)
	}
	if err := db.GetContext(ctx, &keys, `SELECT count(*) FROM vendor_api_keys WHERE vendor_id = $1`, lost); err != nil {
		t.Fatal(err)
	}
	if orgs != 0 || topics != 1 || keys != 0 {
		t.Fatalf("after the delete: org rows %d, topics %d, keys %d; want 0, 1 (the prefix's, not cascaded), 0", orgs, topics, keys)
	}

	// The kept org's row, as it arrives from its owner's resave: the prefix's
	// topic now belongs to it.
	if _, err := db.ExecContext(ctx,
		`INSERT INTO vendors (prefix, display_name, created_at) VALUES ('hx-lost', 'registered at a', 2)`); err != nil {
		t.Fatalf("the kept org's row after the delete: %v", err)
	}

	_, err := db.ExecContext(ctx, `SELECT portal_delete_vendor_row($1)`, lost)
	if err == nil || !strings.Contains(err.Error(), "is not here") {
		t.Fatalf("a second delete of the same row: err = %v, want 'org row ... is not here'", err)
	}
}
