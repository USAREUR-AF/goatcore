package main

import (
	"crypto/x509"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

// The :443 enrollment probe verifies the server certificate: a server whose
// certificate does not chain to the given roots is a failed try, and the same
// server counts once its issuer is trusted.
func TestEnrollTLSVerifiesTheCertificate(t *testing.T) {
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusNotFound)
	}))
	defer srv.Close()
	addr := strings.TrimPrefix(srv.URL, "https://")

	// httptest's certificate is issued for example.com; its issuer is not in an
	// empty pool, so the handshake must fail.
	if r := enrollTLSAt(addr, "example.com", 3*time.Second, x509.NewCertPool()); r.ok != 0 || r.code != "" {
		t.Fatalf("unverified certificate counted as answered: %+v", r)
	}

	roots := x509.NewCertPool()
	roots.AddCert(srv.Certificate())
	r := enrollTLSAt(addr, "example.com", 3*time.Second, roots)
	if r.ok != 1 || r.code != "404" {
		t.Fatalf("verified certificate not counted: %+v", r)
	}

	// A trusted issuer but the wrong name also fails.
	if r := enrollTLSAt(addr, "netbird.other.example", 3*time.Second, roots); r.ok != 0 {
		t.Fatalf("certificate for another name counted as answered: %+v", r)
	}
}
