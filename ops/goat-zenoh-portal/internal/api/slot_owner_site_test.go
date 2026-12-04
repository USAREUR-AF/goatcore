package api_test

// At a site that does not own a slot, the slot's lifecycle route and a
// machine affiliation repair answer 409 not_owner_site (registry schema
// version 12; gate row I6, inventory rows P13 and P16). The portal here has a
// site name and no hub recorded, so it owns no slot and is not the hub.

import (
	"net/http"
	"strings"
	"testing"
)

func TestSlotOwnerRefusalsAnswerNotOwnerSite(t *testing.T) {
	ts, reg := newMachineServer(t)
	ctx := t.Context()
	if err := reg.SetMachineGrant(ctx, "fixture-custodian", 3, "Unit Alpha", "", "fixture-op"); err != nil {
		t.Fatal(err)
	}
	var anchor string
	if err := reg.DB().GetContext(ctx, &anchor, `SELECT slot_id FROM slots ORDER BY idx LIMIT 1`); err != nil {
		t.Fatal(err)
	}
	if err := reg.SetSite(ctx, "site_b"); err != nil {
		t.Fatal(err)
	}
	c := ts.Client()

	life := doJSON(t, c, "PUT", ts.URL+"/api/slots/"+anchor+"/lifecycle", "dev-operator-key", map[string]any{"class": "test"})
	if body := mustReadBody(t, life); life.StatusCode != http.StatusConflict || !strings.Contains(body, "not_owner_site") {
		t.Fatalf("lifecycle at a site that does not own the slot: %d %s, want 409 not_owner_site", life.StatusCode, body)
	}

	url := ts.URL + "/api/machines/affiliation/repair"
	payload := map[string]any{"from": []string{"Unit Alpha"}, "to": "unit-alpha", "reason": "Owner verified same organization"}
	preview := doJSON(t, c, "POST", url, "dev-operator-key", payload)
	if preview.StatusCode != http.StatusOK {
		t.Fatalf("preview: %d %s", preview.StatusCode, mustReadBody(t, preview))
	}
	p := mustReadJSON(t, preview)
	payload["apply"], payload["expected_revision"] = true, p["revision"]
	apply := doJSON(t, c, "POST", url, "dev-operator-key", payload)
	if body := mustReadBody(t, apply); apply.StatusCode != http.StatusConflict || !strings.Contains(body, "not_owner_site") {
		t.Fatalf("affiliation repair away from the hub: %d %s, want 409 not_owner_site", apply.StatusCode, body)
	}
}
