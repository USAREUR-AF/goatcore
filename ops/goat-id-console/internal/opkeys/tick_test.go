package opkeys

import (
	"context"
	"testing"
)

type fakeTickStore struct {
	fakeSite
	locked              bool
	reasserts, purges   int
	reassertN, purgeN   int
	released, lockCalls int
}

func (f *fakeTickStore) ReassertRefusedOperatorKeys(context.Context) (int, error) {
	f.reasserts++
	return f.reassertN, nil
}

func (f *fakeTickStore) PurgeTerminalOperatorKeySecrets(context.Context) (int, error) {
	f.purges++
	return f.purgeN, nil
}

func (f *fakeTickStore) TryOperatorKeyReconcileLock(context.Context) (func(), bool, error) {
	f.lockCalls++
	if f.locked {
		return nil, false, nil
	}
	return func() { f.released++ }, true, nil
}

// One pass of the reconciler: under the site's lock it writes refused keys
// again, deletes the secrets of terminal keys and applies the directory
// reconcile; without the lock (another console process at this site holds it)
// it does nothing.
func TestTick_runsEveryStepUnderTheSiteLock(t *testing.T) {
	d := Dir{Path: t.TempDir()}
	st := &fakeTickStore{
		fakeSite:  fakeSite{active: []string{"ada"}, known: []string{"ada"}, verifiers: map[string]string{"ada": Verifier("op_ada")}},
		reassertN: 2, purgeN: 1,
	}
	out, err := Tick(context.Background(), d, st, "")
	if err != nil {
		t.Fatal(err)
	}
	if !out.Ran || out.Reasserted != 2 || out.Purged != 1 || len(out.Result.Written) != 1 || st.released != 1 {
		t.Fatalf("tick = %+v, released %d", out, st.released)
	}
	if got := keyLine(t, d, "ada"); got != "ada:sha256="+Verifier("op_ada") {
		t.Fatalf("ada.key = %q, want the reconcile applied", got)
	}
	st.locked = true
	out, err = Tick(context.Background(), d, st, "")
	if err != nil || out.Ran || st.reasserts != 1 || st.purges != 1 {
		t.Fatalf("tick without the lock = %+v, %v; reasserts %d purges %d", out, err, st.reasserts, st.purges)
	}
}

// With no directory configured a pass still writes refused keys again and
// deletes the keys of terminal rows: a site's convergence and its secrets do
// not depend on its having a key directory. Nothing touches a directory.
func TestTick_unmanagedDirStillConverges(t *testing.T) {
	st := &fakeTickStore{reassertN: 1, purgeN: 1}
	out, err := Tick(context.Background(), Dir{}, st, "")
	if err != nil || !out.Ran || out.Reasserted != 1 || out.Purged != 1 || st.released != 1 {
		t.Fatalf("tick on an unmanaged dir = %+v, %v, released %d", out, err, st.released)
	}
	if len(out.Result.Written)+len(out.Result.Stale) != 0 {
		t.Fatalf("tick on an unmanaged dir touched files: %+v", out.Result)
	}
}
