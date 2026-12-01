package opkeys

import (
	"context"
	"fmt"
)

// TickStore is what one pass of the reconciler needs from the onboarding
// store: the record (ActiveLister, and the optional listers Reconcile reads),
// the two operator-key upkeep steps of schema version 4, and the lock that
// keeps two console processes at one site from reconciling at once.
type TickStore interface {
	ActiveLister
	ReassertRefusedOperatorKeys(ctx context.Context) (int, error)
	PurgeTerminalOperatorKeySecrets(ctx context.Context) (int, error)
	// TryOperatorKeyReconcileLock takes the site's reconcile lock without
	// waiting. ok is false when another process holds it; release is then nil.
	TryOperatorKeyReconcileLock(ctx context.Context) (release func(), ok bool, err error)
}

// TickResult is what one pass did.
type TickResult struct {
	// Ran is false when the directory is not configured or another console
	// process at this site holds the lock.
	Ran bool
	// Reasserted is how many keys refused at apply were written again.
	Reasserted int
	// Purged is how many secrets of rejected or revoked keys were deleted.
	Purged int
	// Result is the applied directory reconcile.
	Result Result
}

// Tick is one pass of the reconciler that runs at every site (cmd/console,
// OPERATOR_KEY_RECONCILE_INTERVAL). Under the site's lock it writes again each
// key whose replicated change was refused at apply, so the other site receives
// the higher status; deletes the site-local secrets of keys now rejected or
// revoked; and applies Reconcile, which writes each active key's verifier and
// removes the files of terminal keys. A handle known only from a request is
// never acted on (Reconcile).
func Tick(ctx context.Context, d Dir, s TickStore, env string) (TickResult, error) {
	var out TickResult
	if !d.Managed() {
		return out, nil
	}
	release, ok, err := s.TryOperatorKeyReconcileLock(ctx)
	if err != nil {
		return out, fmt.Errorf("operator key reconcile: lock: %w", err)
	}
	if !ok {
		return out, nil
	}
	defer release()
	out.Ran = true
	if out.Reasserted, err = s.ReassertRefusedOperatorKeys(ctx); err != nil {
		return out, err
	}
	if out.Purged, err = s.PurgeTerminalOperatorKeySecrets(ctx); err != nil {
		return out, err
	}
	out.Result, err = d.Reconcile(ctx, s, env, true)
	return out, err
}
