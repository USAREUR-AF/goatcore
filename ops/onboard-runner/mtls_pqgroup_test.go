package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"math/big"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"testing"
	"time"
)

// pqPKI writes a SPIRE-shaped CA bundle and a runner SVID to dir, and returns
// the console's server certificate signed by the same CA.
func pqPKI(t *testing.T, dir, consoleID string) (certFile, keyFile, bundleFile string, server tls.Certificate) {
	t.Helper()
	caKey, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	caTmpl := &x509.Certificate{
		SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "spire-ca"},
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
		IsCA: true, KeyUsage: x509.KeyUsageCertSign, BasicConstraintsValid: true,
	}
	caDER, err := x509.CreateCertificate(rand.Reader, caTmpl, caTmpl, &caKey.PublicKey, caKey)
	if err != nil {
		t.Fatal(err)
	}
	ca, _ := x509.ParseCertificate(caDER)
	issue := func(serial int64, spiffeID string) ([]byte, []byte) {
		key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		if err != nil {
			t.Fatal(err)
		}
		u, _ := url.Parse(spiffeID)
		tmpl := &x509.Certificate{
			SerialNumber: big.NewInt(serial),
			NotBefore:    time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
			KeyUsage:    x509.KeyUsageDigitalSignature,
			ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth, x509.ExtKeyUsageClientAuth},
			URIs:        []*url.URL{u},
		}
		der, err := x509.CreateCertificate(rand.Reader, tmpl, ca, &key.PublicKey, caKey)
		if err != nil {
			t.Fatal(err)
		}
		keyDER, _ := x509.MarshalPKCS8PrivateKey(key)
		return pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der}),
			pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: keyDER})
	}
	cliCert, cliKey := issue(2, "spiffe://zagros.example/onboard-runner")
	srvCert, srvKey := issue(3, consoleID)
	certFile, keyFile, bundleFile = filepath.Join(dir, "cert.pem"), filepath.Join(dir, "key.pem"), filepath.Join(dir, "bundle.pem")
	for p, b := range map[string][]byte{
		certFile:   cliCert,
		keyFile:    cliKey,
		bundleFile: pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: caDER}),
	} {
		if err := os.WriteFile(p, b, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	server, err = tls.X509KeyPair(srvCert, srvKey)
	if err != nil {
		t.Fatal(err)
	}
	return certFile, keyFile, bundleFile, server
}

// TestMTLSClientNegotiatesSecP256r1MLKEM768 is ADR 1305's group probe for the
// runner to console hop: against a Go server with no group list (the console's
// listener), the runner's client negotiates SecP256r1MLKEM768; against a
// server that accepts only P-256, it still connects, on P-256.
func TestMTLSClientNegotiatesSecP256r1MLKEM768(t *testing.T) {
	const consoleID = "spiffe://zagros.example/goat-id-console"
	certFile, keyFile, bundleFile, serverCert := pqPKI(t, t.TempDir(), consoleID)

	for _, tc := range []struct {
		name   string
		groups []tls.CurveID
		want   tls.CurveID
	}{
		{"server with Go defaults", nil, tls.SecP256r1MLKEM768},
		{"server accepting only P-256", []tls.CurveID{tls.CurveP256}, tls.CurveP256},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var serverSaw tls.CurveID
			srv := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				serverSaw = r.TLS.CurveID
				w.WriteHeader(http.StatusNoContent)
			}))
			srv.TLS = &tls.Config{
				Certificates:     []tls.Certificate{serverCert},
				ClientAuth:       tls.RequireAnyClientCert,
				MinVersion:       tls.VersionTLS13,
				CurvePreferences: tc.groups,
			}
			srv.StartTLS()
			defer srv.Close()

			cli, err := mtlsClient(certFile, keyFile, bundleFile, []string{consoleID}, 5*time.Second)
			if err != nil {
				t.Fatal(err)
			}
			resp, err := cli.Get(srv.URL)
			if err != nil {
				t.Fatalf("handshake: %v", err)
			}
			_ = resp.Body.Close()
			if resp.TLS.CurveID != tc.want || serverSaw != tc.want {
				t.Fatalf("negotiated group: client %v, server %v; want %v", resp.TLS.CurveID, serverSaw, tc.want)
			}
			t.Logf("negotiated group %v", resp.TLS.CurveID)
		})
	}
}
