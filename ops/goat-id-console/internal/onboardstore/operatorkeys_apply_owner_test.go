package onboardstore

import (
	"context"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

// At apply, a change that grants a key is accepted only from the key's owner
// site: a site broken into must not grant a key that every site's reconciler
// then writes into its portal's directory. These are refused at apply:
//   - a change that makes a row active, unless the sending node is the row's
//     owner_site;
//   - a change to the verifier of an active row, on the same condition;
//   - an INSERT of a row that is not 'requested';
//   - any change of owner_site (the console has no handover).
//
// A refusal of this kind is recorded and is never written again
// (ReassertRefusedOperatorKeys), so the sites do not exchange it back and
// forth. The test session's sending node is not any site, so every grant
// below comes from a node that does not own the row.
func TestOperatorKeyGrantAtApplyNeedsTheOwnerSite(t *testing.T) {
	ctx := context.Background()
	a := openAt(t, pgtest.DSN(t), siteHub)
	requested := requestedOperatorKey(t, a)
	active := requestedOperatorKey(t, a)
	if _, err := a.ApproveOperatorKey(ctx, active.ID, "admin", nil); err != nil {
		t.Fatal(err)
	}
	verifierBefore := ""
	if err := a.DB().GetContext(ctx, &verifierBefore, `SELECT verifier FROM operator_keys WHERE id = $1`, active.ID); err != nil {
		t.Fatal(err)
	}
	apply := applySession(t, a)

	if _, err := apply.ExecContext(ctx, `UPDATE operator_keys SET status = 'active', verifier = $2 WHERE id = $1`,
		requested.ID, sha256Hex("op_planted")); err != nil {
		t.Fatalf("grant at apply raised %v; a refusal at apply must not stop replication", err)
	}
	if got := keyStatusOf(t, a, requested.ID); got != OperatorKeyRequested {
		t.Errorf("a grant from a node that does not own the row was applied: status %s", got)
	}

	if _, err := apply.ExecContext(ctx, `UPDATE operator_keys SET verifier = $2 WHERE id = $1`,
		active.ID, sha256Hex("op_planted")); err != nil {
		t.Fatal(err)
	}
	var verifierAfter string
	if err := a.DB().GetContext(ctx, &verifierAfter, `SELECT verifier FROM operator_keys WHERE id = $1`, active.ID); err != nil {
		t.Fatal(err)
	}
	if verifierAfter != verifierBefore {
		t.Errorf("an active key's verifier was replaced at apply by a node that does not own it")
	}

	if _, err := apply.ExecContext(ctx, `INSERT INTO operator_keys (id, created_at, handle, env, status, verifier, owner_site)
		VALUES ('opk-planted', 1, 'planted', 'zagros', 'active', $1, 'site_a')`, sha256Hex("op_planted")); err != nil {
		t.Fatal(err)
	}
	if n := countWhere(t, a, `SELECT count(*) FROM operator_keys WHERE id = 'opk-planted'`); n != 0 {
		t.Errorf("an INSERT of an active row was applied")
	}

	if _, err := apply.ExecContext(ctx, `UPDATE operator_keys SET owner_site = 'site_b' WHERE id = $1`, requested.ID); err != nil {
		t.Fatal(err)
	}
	var owner string
	if err := a.DB().GetContext(ctx, &owner, `SELECT owner_site FROM operator_keys WHERE id = $1`, requested.ID); err != nil {
		t.Fatal(err)
	}
	if owner != "site_a" {
		t.Errorf("owner_site changed at apply to %q", owner)
	}

	if n := countWhere(t, a, `SELECT count(*) FROM operator_key_refused WHERE key_id IN ($1, $2, 'opk-planted')`,
		requested.ID, active.ID); n < 4 {
		t.Errorf("refusal records = %d, want one per refused change (4)", n)
	}
	if n, err := a.ReassertRefusedOperatorKeys(ctx); err != nil || n != 0 {
		t.Errorf("reassert after owner refusals = %d, %v; an owner refusal is never written again", n, err)
	}
}
