package registry_test

// Carriage rules and the opt-outs from an org rule, as island mode classes
// them (schema version 14; design island-mode-multi-writer.md §5.3, inventory
// rows P50 to P57): a rule is accepted and extended only at the site that made
// it, revoked at any site in the ledger, archived alike at every site, and
// kept to one live org rule per org per site; an opt-out is changed only at
// the site that owns the source slot, and opting back in keeps the row. One
// database stands for both sites, its site switched with SetSite.

import (
	"errors"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registry"
)

var carriageLimits = registry.CarriageLimits{MaxRule: 90 * 24 * time.Hour, ReactivationWindow: 30 * 24 * time.Hour}

func newRuleAt(t *testing.T, r *registry.Registry, site string) *registry.CarriageRule {
	t.Helper()
	atSite(t, r, site)
	c, err := r.CreateCarriageRule(t.Context(), registry.NewCarriageRule{
		Kind: registry.CarriageKindNamed, SourceOrg: "src-org", PodOrg: "pod-org",
		Until: time.Now().Add(24 * time.Hour).Unix(), Reason: "made at " + site, GrantedBy: "custodian-" + site,
	}, carriageLimits)
	if err != nil {
		t.Fatalf("create a rule at %s: %v", site, err)
	}
	return c
}

// Inventory rows P50 and P52: the site that made a rule owns it.
func TestCarriageRuleAcceptAndExtendOnlyAtTheSiteThatMadeIt(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	c := newRuleAt(t, r, "site_a")
	if c.OwnerSite != "site_a" {
		t.Fatalf("owner_site of a rule made at site_a = %q", c.OwnerSite)
	}

	atSite(t, r, "site_b")
	if _, err := r.AcceptCarriageRule(ctx, c.ID, "pod-custodian"); !errors.Is(err, registry.ErrNotOwnerSite) {
		t.Fatalf("site_b accepts site_a's rule: %v, want ErrNotOwnerSite", err)
	}
	if _, err := r.ExtendCarriageRule(ctx, c.ID, time.Now().Add(48*time.Hour).Unix(), carriageLimits); !errors.Is(err, registry.ErrNotOwnerSite) {
		t.Fatalf("site_b extends site_a's rule: %v, want ErrNotOwnerSite", err)
	}
	if _, err := r.DB().ExecContext(ctx, `DELETE FROM carriage_rules WHERE id = $1`, c.ID); !refusedHere(err) {
		t.Fatalf("a rule deleted: %v, want the refusal", err)
	}
	if _, err := r.DB().ExecContext(ctx, `UPDATE carriage_rules SET owner_site = 'site_b' WHERE id = $1`, c.ID); !refusedHere(err) {
		t.Fatalf("a rule's owner moved: %v, want the refusal", err)
	}

	atSite(t, r, "site_a")
	got, err := r.AcceptCarriageRule(ctx, c.ID, "pod-custodian")
	if err != nil || got.State != registry.CarriageActive {
		t.Fatalf("site_a accepts its own rule: %+v, %v", got, err)
	}
	until := time.Now().Add(48 * time.Hour).Unix()
	if got, err = r.ExtendCarriageRule(ctx, c.ID, until, carriageLimits); err != nil || *got.Until != until {
		t.Fatalf("site_a extends its own rule: %+v, %v", got, err)
	}
}

// Inventory row P53: a revoke is a ledger row at any site, and the rule reads
// as revoked wherever its row was changed after.
func TestCarriageRuleRevokedAtAnySiteInTheLedger(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	c := newRuleAt(t, r, "site_b")

	atSite(t, r, "site_a")
	got, err := r.RevokeCarriageRule(ctx, c.ID, "custodian-a")
	if err != nil {
		t.Fatalf("site_a revokes site_b's rule: %v", err)
	}
	if got.State != registry.CarriageArchived || got.ArchiveReason == nil || *got.ArchiveReason != "revoked" {
		t.Fatalf("rule after the revoke: %+v", got)
	}
	var ledger int
	if err := r.DB().GetContext(ctx, &ledger,
		`SELECT count(*) FROM goat_revocations WHERE kind = 'portal.carriage_rule' AND subject_id = $1`, c.ID); err != nil || ledger != 1 {
		t.Fatalf("ledger rows for the rule = %d, %v", ledger, err)
	}
	if _, err := r.RevokeCarriageRule(ctx, c.ID, "custodian-a"); !errors.Is(err, registry.ErrCarriageNotActive) {
		t.Fatalf("a second revoke: %v, want ErrCarriageNotActive", err)
	}

	// The owner's extend, made where the revoke had not arrived, replaces the
	// archived row (last write wins); the rule still reads as revoked.
	until := time.Now().Add(72 * time.Hour).Unix()
	tx, err := r.DB().BeginTxx(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := tx.ExecContext(ctx, `SET LOCAL session_replication_role = replica`); err != nil {
		t.Fatal(err)
	}
	if _, err := tx.ExecContext(ctx,
		`UPDATE carriage_rules SET state = 'active', archived_at = NULL, archive_reason = NULL, archived_by = NULL, until = $1 WHERE id = $2`,
		until, c.ID); err != nil {
		t.Fatal(err)
	}
	if err := tx.Commit(); err != nil {
		t.Fatal(err)
	}
	got, err = r.CarriageRule(ctx, c.ID)
	if err != nil || got.State != registry.CarriageArchived || *got.ArchiveReason != "revoked" || *got.Until != until {
		t.Fatalf("rule revoked in the ledger, its row extended after: %+v, %v", got, err)
	}
}

// Inventory rows P55 and P53: the archive any site makes writes the same row.
func TestCarriageRuleArchiveWritesTheSameRowAtEverySite(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	c := newRuleAt(t, r, "site_a")
	past := time.Now().Add(-time.Hour).Unix()
	atSite(t, r, "site_a")
	if _, err := r.DB().ExecContext(ctx, `UPDATE carriage_rules SET until = $1 WHERE id = $2`, past, c.ID); err != nil {
		t.Fatal(err)
	}
	atSite(t, r, "site_b")
	if n, err := r.ArchiveExpiredCarriageRules(ctx); err != nil || n != 1 {
		t.Fatalf("site_b archives site_a's expired rule: %d, %v", n, err)
	}
	var row string
	if err := r.DB().GetContext(ctx, &row,
		`SELECT state || '/' || archive_reason || '/' || archived_at || '/' || updated_at || '/' || archived_by FROM carriage_rules WHERE id = $1`, c.ID); err != nil {
		t.Fatal(err)
	}
	want := strings.Join([]string{"archived", "expired", strconv.FormatInt(past, 10), strconv.FormatInt(past, 10), "expiry"}, "/")
	if row != want {
		t.Fatalf("archived row = %q, want %q", row, want)
	}

	// Any other change away from the owner, archive-shaped or not, is refused.
	d := newRuleAt(t, r, "site_a")
	atSite(t, r, "site_b")
	if _, err := r.DB().ExecContext(ctx,
		`UPDATE carriage_rules SET state = 'archived', archived_at = 1, archive_reason = 'expired', archived_by = 'expiry', updated_at = 1 WHERE id = $1`, d.ID); !refusedHere(err) {
		t.Fatalf("site_b archives a rule that has not expired: %v, want the refusal", err)
	}
}

// Inventory row P51: one live org rule per org per site; two are a queue entry.
func TestOrgRuleKeptPerSiteAndListedInValueCollisions(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	for _, site := range []string{"site_a", "site_b"} {
		atSite(t, r, site)
		if _, rule, err := r.RegisterCarriagePod(ctx, "pod-at-"+site, "org-x", nil, "operator"); err != nil || rule == nil {
			t.Fatalf("register a pod of org-x at %s: %+v, %v", site, rule, err)
		}
	}
	var live int
	if err := r.DB().GetContext(ctx, &live,
		`SELECT count(*) FROM carriage_rules WHERE kind = 'org' AND source_org = 'org-x' AND state <> 'archived'`); err != nil {
		t.Fatal(err)
	}
	if live != 1 {
		t.Fatalf("live org rules after two registrations in one database = %d, want 1 (the second site reads the first's)", live)
	}
	// A rule made at the other site while cut off arrives through Spock's apply.
	if _, err := r.DB().ExecContext(ctx, `SET session_replication_role = replica;
		INSERT INTO carriage_rules (id, kind, source_org, pod_org, reason, granted_by, accepted_by, state, created_at, updated_at, owner_site)
		VALUES ('cr_fromsiteb00000000', 'org', 'org-x', 'org-x', 'made at b', 'org-x', 'org-x', 'active', 1, 1, 'site_b');
		SET session_replication_role = origin;`); err != nil {
		t.Fatalf("the other site's org rule arrives: %v", err)
	}
	var entries int
	if err := r.DB().GetContext(ctx, &entries,
		`SELECT count(*) FROM value_collisions WHERE table_name = 'carriage_rules' AND value = 'org-x'`); err != nil || entries != 1 {
		t.Fatalf("queue entries for org-x = %d, %v", entries, err)
	}
	atSite(t, r, "site_b")
	if _, err := r.DB().ExecContext(ctx,
		`INSERT INTO carriage_rules (id, kind, source_org, pod_org, reason, granted_by, state, created_at, updated_at)
		 VALUES ('cr_secondatb00000000', 'org', 'org-x', 'org-x', 'again', 'org-x', 'active', 1, 1)`); err == nil {
		t.Fatal("a second live org rule for org-x made at site_b")
	}
}

// Inventory row P57: an opt-out belongs to the site that owns the source slot,
// and opting back in keeps the row.
func TestCarriageOptOutOnlyAtTheSourceSlotsSite(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	s := ownedSlot(t, r) // site_b's slot 2; the registry is at site_b
	if err := r.SetCarriageOptOut(ctx, s.SlotID, true, "custodian-b"); err != nil {
		t.Fatalf("site_b opts its own source out: %v", err)
	}
	atSite(t, r, "site_a")
	if err := r.SetCarriageOptOut(ctx, s.SlotID, false, "custodian-a"); !errors.Is(err, registry.ErrNotOwnerSite) {
		t.Fatalf("site_a opts site_b's source back in: %v, want ErrNotOwnerSite", err)
	}
	if _, err := r.DB().ExecContext(ctx, `DELETE FROM carriage_opt_outs WHERE source_slot = $1`, s.SlotID); !refusedHere(err) {
		t.Fatalf("an opt-out deleted: %v, want the refusal", err)
	}
	atSite(t, r, "site_b")
	if err := r.SetCarriageOptOut(ctx, s.SlotID, false, "custodian-b"); err != nil {
		t.Fatalf("site_b opts its source back in: %v", err)
	}
	var rows, out int
	if err := r.DB().GetContext(ctx, &rows, `SELECT count(*) FROM carriage_opt_outs WHERE source_slot = $1`, s.SlotID); err != nil {
		t.Fatal(err)
	}
	if err := r.DB().GetContext(ctx, &out, `SELECT count(*) FROM carriage_opt_outs WHERE source_slot = $1 AND opted_in_at IS NULL`, s.SlotID); err != nil {
		t.Fatal(err)
	}
	if rows != 1 || out != 0 {
		t.Fatalf("after opting back in: %d rows, %d opted out; want 1, 0", rows, out)
	}
	if err := r.SetCarriageOptOut(ctx, s.SlotID, true, "custodian-b"); err != nil {
		t.Fatalf("site_b opts out again: %v", err)
	}
	if err := r.DB().GetContext(ctx, &out, `SELECT count(*) FROM carriage_opt_outs WHERE source_slot = $1 AND opted_in_at IS NULL`, s.SlotID); err != nil || out != 1 {
		t.Fatalf("opted out again: %d, %v", out, err)
	}
}
