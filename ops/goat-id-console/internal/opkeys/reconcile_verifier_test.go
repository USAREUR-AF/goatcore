package opkeys

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// The reconciler that runs at every site (cmd/console, OPERATOR_KEY_RECONCILE_INTERVAL)
// writes each active key's verifier from the replicated rows and removes the
// files of keys whose row is terminal (rejected or revoked) at this site. A
// handle known here only from a request is never acted on.

type fakeSite struct {
	active    []string
	known     []string
	revoked   []string
	verifiers map[string]string
	terminal  []string
}

func (f fakeSite) ActiveHandles(context.Context, string) ([]string, error) { return f.active, nil }
func (f fakeSite) KnownHandles(context.Context, string) ([]string, error)  { return f.known, nil }
func (f fakeSite) RevokedHandles(context.Context, string) ([]string, error) {
	return f.revoked, nil
}
func (f fakeSite) ActiveVerifiers(context.Context, string) (map[string]string, error) {
	return f.verifiers, nil
}
func (f fakeSite) TerminalHandles(context.Context, string) ([]string, error) { return f.terminal, nil }

func keyLine(t *testing.T, d Dir, handle string) string {
	t.Helper()
	body, err := os.ReadFile(filepath.Join(d.Path, handle+".key"))
	if err != nil {
		return ""
	}
	for _, line := range strings.Split(string(body), "\n") {
		if line != "" && !strings.HasPrefix(line, "#") {
			return line
		}
	}
	return ""
}

func TestVerifierIsTheSHA256HexOfTheKey(t *testing.T) {
	sum := sha256.Sum256([]byte("op_deadbeef"))
	if got := Verifier("op_deadbeef"); got != hex.EncodeToString(sum[:]) {
		t.Fatalf("Verifier = %q", got)
	}
}

// An active key whose row carries a verifier gets its file at every site;
// a managed file that holds anything else for it (the key itself, written
// before verifiers) is rewritten to the verifier.
func TestReconcile_writesEachActiveVerifier(t *testing.T) {
	d := Dir{Path: t.TempDir()}
	if err := os.WriteFile(filepath.Join(d.Path, "grace.key"),
		[]byte("# managed by goat-id-console — edit through the console, not here\ngrace:op_grace\n"), 0o640); err != nil {
		t.Fatal(err)
	}
	site := fakeSite{
		active:    []string{"ada", "grace", "legacy"},
		known:     []string{"ada", "grace", "legacy"},
		verifiers: map[string]string{"ada": Verifier("op_ada"), "grace": Verifier("op_grace")},
	}
	res, err := d.Reconcile(context.Background(), site, "", true)
	if err != nil {
		t.Fatal(err)
	}
	if got := keyLine(t, d, "ada"); got != "ada:sha256="+Verifier("op_ada") {
		t.Fatalf("ada.key = %q", got)
	}
	if got := keyLine(t, d, "grace"); got != "grace:sha256="+Verifier("op_grace") {
		t.Fatalf("grace.key = %q, want rewritten to the verifier", got)
	}
	if strings.Join(res.Written, ",") != "ada,grace" {
		t.Fatalf("Written = %v", res.Written)
	}
	// A key with no verifier (collected before verifiers existed) cannot be
	// written from the record: it stays reported as missing.
	if strings.Join(res.Missing, ",") != "legacy" {
		t.Fatalf("Missing = %v, want [legacy]", res.Missing)
	}
	// A dry run writes nothing.
	d2 := Dir{Path: t.TempDir()}
	if res, err := d2.Reconcile(context.Background(), site, "", false); err != nil || len(res.Written) != 2 {
		t.Fatalf("dry run = %+v, %v", res, err)
	}
	if hs, _ := d2.Handles(); len(hs) != 0 {
		t.Fatalf("a dry run wrote %v", hs)
	}
}

// A managed file holding a verifier, for a handle whose row is rejected or
// revoked here and with no active row, is removed, whether or not this site's
// row says the key was issued: the site that approved it may have lost the approval to a reject or
// revoke made elsewhere, and its file must go. A handle known only from a
// request (this site's copy is stale) and an unmanaged file are left alone.
func TestReconcile_removesTheFilesOfTerminalKeysOnly(t *testing.T) {
	d := Dir{Path: t.TempDir()}
	for _, h := range []string{"lost-to-reject", "lost-to-revoke", "stale-here"} {
		if err := d.Write(h, "op_"+h); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(d.Path, "service.key"), []byte("service:op_service\n"), 0o640); err != nil {
		t.Fatal(err)
	}
	// A key file this console wrote before verifiers, holding the key: the
	// sweep leaves it (it may be a key issued before the registry, or one whose
	// row is gone); only the revoke of an issued row removes it.
	if err := os.WriteFile(filepath.Join(d.Path, "legacy-plain.key"),
		[]byte(managedHeader+" — edit through the console, not here\nlegacy-plain:op_legacy\n"), 0o640); err != nil {
		t.Fatal(err)
	}
	site := fakeSite{
		known:    []string{"lost-to-reject", "lost-to-revoke", "stale-here", "service", "legacy-plain"},
		terminal: []string{"lost-to-reject", "lost-to-revoke", "service", "legacy-plain"},
	}
	res, err := d.Reconcile(context.Background(), site, "", true)
	if err != nil {
		t.Fatal(err)
	}
	have, _ := d.Handles()
	if strings.Join(have, ",") != "legacy-plain,service,stale-here" {
		t.Fatalf("files left = %v, want [legacy-plain service stale-here]", have)
	}
	if strings.Join(res.Stale, ",") != "lost-to-reject,lost-to-revoke" {
		t.Fatalf("Stale = %v", res.Stale)
	}
}
