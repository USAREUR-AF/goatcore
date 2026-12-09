package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"encoding/pem"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/usareur-af/goatcore/ops/enrollment/bundle"
)

// writeCAPubkey writes a fresh CA's SPKI PUBLIC KEY PEM (the form ca-init writes to
// ops/enrollment/public-keys/<ca-id>.pem) and returns its path and signer.
func writeCAPubkey(t *testing.T, dir, name string) (string, func([]byte) ([]byte, error)) {
	t.Helper()
	priv, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatalf("gen ca: %v", err)
	}
	der, err := x509.MarshalPKIXPublicKey(&priv.PublicKey)
	if err != nil {
		t.Fatalf("marshal ca pubkey: %v", err)
	}
	p := filepath.Join(dir, name)
	if err := os.WriteFile(p, pem.EncodeToMemory(&pem.Block{Type: "PUBLIC KEY", Bytes: der}), 0o600); err != nil {
		t.Fatalf("write ca pubkey: %v", err)
	}
	return p, func(msg []byte) ([]byte, error) {
		d := sha256.Sum256(msg)
		return ecdsa.SignASN1(rand.Reader, priv, d[:])
	}
}

func writeBundle(t *testing.T, dir string, b *bundle.EnrollmentBundle) string {
	t.Helper()
	wire, err := b.Marshal()
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	p := filepath.Join(dir, "enrollment.cbor")
	if err := os.WriteFile(p, wire, 0o600); err != nil {
		t.Fatalf("write bundle: %v", err)
	}
	return p
}

func TestReadVerified(t *testing.T) {
	dir := t.TempDir()
	caPath, sign := writeCAPubkey(t, dir, "ca.pub")
	otherPath, _ := writeCAPubkey(t, dir, "other.pub")
	notPEM := filepath.Join(dir, "not.pem")
	if err := os.WriteFile(notPEM, []byte("not a pem file\n"), 0o600); err != nil {
		t.Fatal(err)
	}

	signed := func(t *testing.T) *bundle.EnrollmentBundle {
		b := newFixture(t)
		if err := b.Sign(sign); err != nil {
			t.Fatalf("sign: %v", err)
		}
		return b
	}

	cases := []struct {
		name     string
		bundle   func(t *testing.T) *bundle.EnrollmentBundle // nil: no bundle file written
		caPath   string
		wantCode int
	}{
		{"signed by the CA", signed, caPath, 0},
		{"signed by another key", signed, otherPath, 4},
		{"field changed after signing", func(t *testing.T) *bundle.EnrollmentBundle {
			b := signed(t)
			b.SnitchProbeKey[0] ^= 0xff
			return b
		}, caPath, 4},
		{"unsigned", newFixture, caPath, 4},
		{"bundle file missing", nil, caPath, 1},
		{"CA pubkey file missing", signed, filepath.Join(dir, "absent.pub"), 1},
		{"CA pubkey not PEM", signed, notPEM, 1},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			sub := t.TempDir()
			path := filepath.Join(sub, "enrollment.cbor")
			if tc.bundle != nil {
				path = writeBundle(t, sub, tc.bundle(t))
			}
			b, code, err := readVerified(path, tc.caPath)
			if code != tc.wantCode {
				t.Fatalf("exit code = %d (err %v); want %d", code, err, tc.wantCode)
			}
			if tc.wantCode == 0 {
				if err != nil || b == nil {
					t.Fatalf("readVerified = %v, %v; want a bundle", b, err)
				}
				return
			}
			if err == nil || b != nil {
				t.Fatalf("readVerified = %v, %v; want no bundle and an error", b, err)
			}
		})
	}
}

// TestCLI_NoFieldWithoutVerify builds bundle-extract and checks that no field reaches stdout
// unless the bundle verifies against --ca-pubkey.
func TestCLI_NoFieldWithoutVerify(t *testing.T) {
	if testing.Short() {
		t.Skip("builds the binary")
	}
	if _, err := exec.LookPath("go"); err != nil {
		t.Skip("go not on PATH")
	}
	dir := t.TempDir()
	bin := filepath.Join(dir, "bundle-extract")
	if out, err := exec.Command("go", "build", "-o", bin, ".").CombinedOutput(); err != nil {
		t.Fatalf("go build: %v\n%s", err, out)
	}
	caPath, sign := writeCAPubkey(t, dir, "ca.pub")
	otherPath, _ := writeCAPubkey(t, dir, "other.pub")
	b := newFixture(t)
	if err := b.Sign(sign); err != nil {
		t.Fatalf("sign: %v", err)
	}
	bundlePath := writeBundle(t, dir, b)

	cases := []struct {
		name     string
		args     []string
		wantCode int
	}{
		{"verified", []string{"--ca-pubkey", caPath, "--field", "snitch_probe_key", "--hex", bundlePath}, 0},
		{"no --ca-pubkey", []string{"--field", "snitch_probe_key", "--hex", bundlePath}, 2},
		{"wrong CA", []string{"--ca-pubkey", otherPath, "--field", "snitch_probe_key", "--hex", bundlePath}, 4},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			var stdout strings.Builder
			cmd := exec.Command(bin, tc.args...)
			cmd.Stdout = &stdout
			err := cmd.Run()
			code := 0
			var ee *exec.ExitError
			if errors.As(err, &ee) {
				code = ee.ExitCode()
			} else if err != nil {
				t.Fatalf("run: %v", err)
			}
			if code != tc.wantCode {
				t.Fatalf("exit code = %d; want %d", code, tc.wantCode)
			}
			got := strings.TrimSpace(stdout.String())
			if tc.wantCode == 0 {
				if len(got) != 64 || !strings.HasPrefix(got, "aa") || !strings.HasSuffix(got, "bb") {
					t.Fatalf("stdout = %q; want the 64-hex probe key aa...bb", got)
				}
				return
			}
			if got != "" {
				t.Fatalf("stdout = %q; want nothing when the bundle is not verified", got)
			}
		})
	}
}
