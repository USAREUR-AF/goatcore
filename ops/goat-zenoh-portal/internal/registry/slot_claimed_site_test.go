package registry_test

// Schema version 30 (docs/design/phoenix-provenance.md §5): a slot's claim
// records the site that made it, slots.claimed_site, so the site that claimed
// a slot is known after the ranges are cut again. Ending the assignment
// empties it. It is part of the claim (design island-mode-multi-writer.md
// §3.1 class 2): written only at the slot's owner site and only as that site,
// and another site's apply keeps a value from a site that does not own the
// slot, or one that names a site other than its sender, out. One database
// stands for every site, its site switched with SetSite.

import (
	"testing"
)

func TestAClaimRecordsTheSiteThatMadeIt(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	s := ownedSlot(t, r) // ranges site_a:0-1, site_b:2-3; claimed at site_b
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "site_b" {
		t.Fatalf("claimed_site = %q, want site_b", got)
	}
	// The hub claims a slot of its own range as itself.
	atSite(t, r, "site_a")
	h, err := r.AllocateSlot(t.Context(), "sys-a")
	if err != nil || h.Idx != 0 {
		t.Fatalf("claim at site_a = %+v, %v", h, err)
	}
	if got := slotColumn(t, r, h.SlotID, "claimed_site"); got != "site_a" {
		t.Fatalf("claimed_site of the hub's claim = %q, want site_a", got)
	}
}

// A portal with no site name (a one-site goatnet) records no site: an empty
// claimed_site reads as unrecorded.
func TestAClaimAtAOneSitePortalRecordsNoSite(t *testing.T) {
	r := open(t)
	ctx := t.Context()
	if _, err := r.InitializeSlotPool(ctx, "claimed-site-one-site", 2); err != nil {
		t.Fatal(err)
	}
	s, err := r.AllocateSlot(ctx, "sys-one")
	if err != nil {
		t.Fatal(err)
	}
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "" {
		t.Fatalf("claimed_site at a one-site portal = %q, want empty", got)
	}
}

func TestFreeingASlotEmptiesItsClaimingSite(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	s := ownedSlot(t, r)
	if freed, err := r.RevokeAssignedSlot(ctx, s.SlotID); err != nil || !freed {
		t.Fatalf("RevokeAssignedSlot = %v, %v", freed, err)
	}
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "" {
		t.Fatalf("claimed_site after RevokeAssignedSlot = %q, want empty", got)
	}
	o, err := r.AllocateSlot(ctx, "sys-b2")
	if err != nil {
		t.Fatal(err)
	}
	if got := slotColumn(t, r, o.SlotID, "claimed_site"); got != "site_b" {
		t.Fatalf("claimed_site of the second claim = %q, want site_b", got)
	}
	if err := r.RevokeSlot(ctx, o.SlotID); err != nil {
		t.Fatal(err)
	}
	if got := slotColumn(t, r, o.SlotID, "claimed_site"); got != "" {
		t.Fatalf("claimed_site after RevokeSlot = %q, want empty", got)
	}
}

// A write of the column outside a claim or a free is refused: at the owner,
// a value naming another site, or the site itself without a new assignment;
// away from the owner, any change.
func TestAWriteOfTheClaimingSiteOutsideAClaimIsRefused(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ctx := t.Context()
	s := ownedSlot(t, r) // at site_b, the owner
	for _, q := range []string{
		`UPDATE slots SET claimed_site = 'site_c' WHERE slot_id = $1`,
		`UPDATE slots SET claimed_site = '' WHERE slot_id = $1`,
		`UPDATE slots SET assignment_id = gen_random_uuid()::text, claimed_site = 'site_a' WHERE slot_id = $1`,
	} {
		if _, err := r.DB().ExecContext(ctx, q, s.SlotID); !refusedHere(err) {
			t.Errorf("at the owner site_b: %s: %v, want GP001", q, err)
		}
	}
	atSite(t, r, "site_a")
	if _, err := r.DB().ExecContext(ctx, `UPDATE slots SET claimed_site = 'site_a' WHERE slot_id = $1`, s.SlotID); !refusedHere(err) {
		t.Errorf("at site_a, which does not own the slot, a change of claimed_site: %v, want GP001", err)
	}
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "site_b" {
		t.Fatalf("claimed_site = %q after refused writes, want site_b", got)
	}
}

// Another site's apply: the owner's claim and free apply; a change from a
// site that does not own the slot, or an owner's value naming another site,
// keeps this site's value and is recorded as refused.
func TestApplyTakesTheClaimingSiteOnlyFromTheOwnerAsItself(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	s := ownedSlot(t, r)
	atSite(t, r, "site_a")
	standInSender(t, r)

	applyFrom(t, r, "site_c", `UPDATE slots SET claimed_site = 'site_c' WHERE slot_id = '`+s.SlotID+`'`)
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "site_b" {
		t.Errorf("claimed_site = %q after site_c's change, want site_b kept", got)
	}
	applyFrom(t, r, "site_b", `UPDATE slots SET claimed_site = 'site_c' WHERE slot_id = '`+s.SlotID+`'`)
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "site_b" {
		t.Errorf("claimed_site = %q after the owner named site_c, want site_b kept", got)
	}
	if got := refusals(t, r, s.SlotID); len(got) != 2 {
		t.Errorf("refusals = %v, want two", got)
	}

	applyFrom(t, r, "site_b", `UPDATE slots SET assigned_to = NULL, assigned_at = NULL, revoked_at = 1,
		generation = generation + 1, claimed_site = '' WHERE slot_id = '`+s.SlotID+`'`)
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "" {
		t.Errorf("claimed_site = %q after the owner's free, want empty", got)
	}
	applyFrom(t, r, "site_b", `UPDATE slots SET assigned_to = 'sys-n', assigned_at = 2, revoked_at = NULL,
		assignment_id = gen_random_uuid()::text, generation = generation + 1, claimed_site = 'site_b'
		WHERE slot_id = '`+s.SlotID+`'`)
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "site_b" {
		t.Errorf("claimed_site = %q after the owner's new claim, want site_b", got)
	}
	if got := refusals(t, r, s.SlotID); len(got) != 2 {
		t.Errorf("refusals = %v after the owner's free and claim, want still two", got)
	}
}

// An unassigned row another site inserts is taken only with no claiming site.
func TestApplyOfAnUnassignedRowNamingAClaimingSiteIsRefused(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	ownedSlot(t, r)
	atSite(t, r, "site_a")
	standInSender(t, r)
	applyFrom(t, r, "site_c",
		`INSERT INTO slots (slot_id, idx) VALUES ('slot-new-8', 8)`,
		`INSERT INTO slots (slot_id, idx, claimed_site) VALUES ('slot-new-9', 9, 'site_c')`)
	for slot, want := range map[string]int{"slot-new-8": 1, "slot-new-9": 0} {
		var n int
		if err := r.DB().GetContext(t.Context(), &n, `SELECT count(*) FROM slots WHERE slot_id = $1`, slot); err != nil {
			t.Fatal(err)
		}
		if n != want {
			t.Errorf("%s from site_c: %d rows, want %d", slot, n, want)
		}
	}
}

// A free from a site that does not own the slot (version 12 lets any site
// free one) applies whole: it empties the claiming site with assigned_to, as
// it did at the site that freed it, and is not recorded as refused.
func TestApplyOfANonOwnersFreeEmptiesTheClaimingSite(t *testing.T) {
	r, _ := openWithHubEpoch(t, "site_a", testEpoch)
	s := ownedSlot(t, r)
	atSite(t, r, "site_a")
	standInSender(t, r)

	applyFrom(t, r, "site_c", `UPDATE slots SET assigned_to = NULL, assigned_at = NULL, revoked_at = 1,
		claimed_site = '', generation = generation + 1 WHERE slot_id = '`+s.SlotID+`'`)
	if got := slotColumn(t, r, s.SlotID, "assigned_to"); got != "" {
		t.Errorf("assigned_to = %q after site_c's free, want empty", got)
	}
	if got := slotColumn(t, r, s.SlotID, "claimed_site"); got != "" {
		t.Errorf("claimed_site = %q after site_c's free, want empty", got)
	}
	if got := refusals(t, r, s.SlotID); len(got) != 0 {
		t.Errorf("refusals = %v after site_c's free, want none", got)
	}
}
