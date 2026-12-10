package api_test

import (
	"net/http"
	"testing"
)

// GET /api/slots/lifecycle lists each assigned slot's current leaf and when it
// expires, so an operator rotates it before it does; a rotation moves the row
// to the new leaf, and an offboarded slot has no row.
func TestSlotLifecycle_listsTheCurrentLeafExpiry(t *testing.T) {
	url, _, reg, _ := newFragmentServer(t)
	c := &http.Client{}

	resp := doJSON(t, c, "POST", url+"/api/vendors", "dev-operator-key",
		map[string]any{"prefix": "alpha", "identity_id": slotFragmentIdentity})
	if resp.StatusCode != http.StatusCreated {
		t.Fatalf("onboard: %d %s", resp.StatusCode, mustReadBody(t, resp))
	}
	anchor, _ := mustReadJSON(t, resp)["slot_id"].(string)
	resp = doJSON(t, c, "POST", url+"/api/vendors/"+anchor+"/rotate", "dev-operator-key", nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("rotate: %d %s", resp.StatusCode, mustReadBody(t, resp))
	}

	leaf := func() map[string]any {
		t.Helper()
		resp := doJSON(t, c, "GET", url+"/api/slots/lifecycle", "dev-operator-key", nil)
		if resp.StatusCode != http.StatusOK {
			t.Fatalf("lifecycle: %d %s", resp.StatusCode, mustReadBody(t, resp))
		}
		leaves, _ := mustReadJSON(t, resp)["leaves"].(map[string]any)
		row, _ := leaves[anchor].(map[string]any)
		return row
	}
	recorded, err := reg.SlotLeaves(t.Context(), anchor)
	if err != nil || len(recorded) != 2 {
		t.Fatalf("leaves on file = %d (%v), want 2", len(recorded), err)
	}
	row := leaf()
	if row == nil || row["generation"] != float64(2) || row["serial"] != recorded[1].Serial ||
		row["not_after"] != float64(recorded[1].NotAfter) {
		t.Fatalf("lifecycle leaf row = %v, want the generation-2 leaf %+v", row, recorded[1])
	}

	resp = doJSON(t, c, "DELETE", url+"/api/vendors/"+anchor, "dev-operator-key", nil)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("delete: %d %s", resp.StatusCode, mustReadBody(t, resp))
	}
	if row := leaf(); row != nil {
		t.Fatalf("an offboarded slot still lists a leaf: %v", row)
	}
}
