package config

import (
	"crypto/sha256"
	"encoding/hex"
	"strings"
	"testing"
)

func verifierOf(secret string) string {
	sum := sha256.Sum256([]byte(secret))
	return "sha256=" + hex.EncodeToString(sum[:])
}

// A directory file may hold a key's sha256 verifier instead of the key: the
// portal accepts the token whose digest matches, and nothing else. A site can
// then be given the verifier of a key approved elsewhere without the key
// itself (docs/design/island-mode-multi-writer.md §3.2).
func TestOperatorKeyStore_acceptsAVerifierLine(t *testing.T) {
	dir := t.TempDir()
	writeKeyFile(t, dir, "ada.key", "ada:"+verifierOf("op_0123456789abcdef0123456789abcdef")+"\n")
	s := mustStore(t, nil, dir)
	if got := s.Match([]byte("op_0123456789abcdef0123456789abcdef")); got != "ada" {
		t.Fatalf("the key whose digest is on file: actor %q, want ada", got)
	}
	for _, bad := range []string{"op_0123456789abcdef0123456789abcdee", "", verifierOf("op_0123456789abcdef0123456789abcdef")} {
		if got := s.Match([]byte(bad)); got != "" {
			t.Fatalf("token %q matched %q; only the key itself may match", bad, got)
		}
	}
}

// Plaintext and verifier lines live side by side, in one file or several, and
// each authenticates only its own key.
func TestOperatorKeyStore_mixesPlaintextAndVerifierLines(t *testing.T) {
	dir := t.TempDir()
	writeKeyFile(t, dir, "mixed.key", "ada:op_plain_ada\nbob:"+verifierOf("op_bob_secret")+"\n")
	writeKeyFile(t, dir, "cy.key", "cy:"+verifierOf("op_cy_secret")+"\n")
	s := mustStore(t, nil, dir)
	for token, want := range map[string]string{"op_plain_ada": "ada", "op_bob_secret": "bob", "op_cy_secret": "cy", "op_nobody": ""} {
		if got := s.Match([]byte(token)); got != want {
			t.Errorf("token %q: actor %q, want %q", token, got, want)
		}
	}
	if got := s.Len(); got != 3 {
		t.Errorf("Len = %d, want 3", got)
	}
}

// A verifier that is not 64 lowercase hex digits is refused as a malformed
// line, naming the file and line but never the line's text.
func TestOperatorKeyStore_refusesAMalformedVerifier(t *testing.T) {
	for _, digest := range []string{
		"sha256=",
		"sha256=abc",
		"sha256=" + strings.Repeat("g", 64),
		"sha256=" + strings.Repeat("A", 64),
		"sha256=" + strings.Repeat("a", 63),
		"sha256=" + strings.Repeat("a", 65),
	} {
		dir := t.TempDir()
		writeKeyFile(t, dir, "bad.key", "ada:"+digest+"\n")
		_, err := NewOperatorKeyStore(nil, dir)
		if err == nil {
			t.Fatalf("verifier %q: store opened, want a refusal", digest)
		}
		if !strings.Contains(err.Error(), "bad.key") || !strings.Contains(err.Error(), "line 1") {
			t.Fatalf("verifier %q: error %q does not name the file and line", digest, err)
		}
		if body := strings.TrimPrefix(digest, "sha256="); body != "" && strings.Contains(err.Error(), body) {
			t.Fatalf("verifier %q: error quotes the line: %q", digest, err)
		}
	}
}
