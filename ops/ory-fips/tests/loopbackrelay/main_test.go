package main

// Tests for loopback_relay.go, built with upstream_mtls.go in package main as
// the Dockerfile's admin-loopback-test stage does.

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"io"
	"math/big"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

const (
	relayID = "spiffe://example.org/hydra-admin-loopback"
	hydraID = "spiffe://example.org/hydra"
)

type testCA struct {
	cert *x509.Certificate
	key  *ecdsa.PrivateKey
	pem  []byte
}

var serial int64

func newCA(t *testing.T, name string) testCA {
	t.Helper()
	key, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	serial++
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(serial), Subject: pkix.Name{CommonName: name},
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
		IsCA: true, BasicConstraintsValid: true, KeyUsage: x509.KeyUsageCertSign,
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	c, _ := x509.ParseCertificate(der)
	return testCA{c, key, pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})}
}

// svid issues an SVID-shaped certificate with one URI SAN, for server and
// client auth, as PEM files in dir and as a tls.Certificate.
func (ca testCA) svid(t *testing.T, dir, name, id string) (certFile, keyFile string, c tls.Certificate) {
	t.Helper()
	key, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	serial++
	u, _ := url.Parse(id)
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(serial),
		NotBefore:    time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
		KeyUsage:    x509.KeyUsageDigitalSignature,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth, x509.ExtKeyUsageClientAuth},
		URIs:        []*url.URL{u}, IPAddresses: []net.IP{net.ParseIP("127.0.0.1")},
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, ca.cert, &key.PublicKey, ca.key)
	if err != nil {
		t.Fatal(err)
	}
	kder, _ := x509.MarshalPKCS8PrivateKey(key)
	certPEM := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
	keyPEM := pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: kder})
	certFile, keyFile = filepath.Join(dir, name+".pem"), filepath.Join(dir, name+"-key.pem")
	if err := os.WriteFile(certFile, certPEM, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(keyFile, keyPEM, 0o600); err != nil {
		t.Fatal(err)
	}
	c, err = tls.X509KeyPair(certPEM, keyPEM)
	if err != nil {
		t.Fatal(err)
	}
	return certFile, keyFile, c
}

// upstream is an HTTPS server like Hydra's admin listener with client_auth.go:
// it requires a client certificate from ca and offers h2 and http/1.1. It
// records the client's URI SAN, the negotiated protocol and how many requests
// reached the handler.
type upstream struct {
	srv   *httptest.Server
	hits  atomic.Int32
	uri   atomic.Value
	proto atomic.Value
}

func newUpstream(t *testing.T, clientCA testCA, serverCert tls.Certificate) *upstream {
	t.Helper()
	pool := x509.NewCertPool()
	pool.AddCert(clientCA.cert)
	u := &upstream{}
	u.srv = httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		u.hits.Add(1)
		if len(r.TLS.PeerCertificates) > 0 && len(r.TLS.PeerCertificates[0].URIs) == 1 {
			u.uri.Store(r.TLS.PeerCertificates[0].URIs[0].String())
		}
		u.proto.Store(r.TLS.NegotiatedProtocol + " " + r.Proto)
		_, _ = io.WriteString(w, "ready "+r.URL.Path)
	}))
	u.srv.EnableHTTP2 = true
	u.srv.TLS = &tls.Config{
		Certificates: []tls.Certificate{serverCert},
		ClientAuth:   tls.RequireAndVerifyClientCert,
		ClientCAs:    pool,
		MinVersion:   tls.VersionTLS13,
		NextProtos:   []string{"h2", "http/1.1"},
	}
	u.srv.StartTLS()
	t.Cleanup(u.srv.Close)
	return u
}

func (u *upstream) addr() string { return strings.TrimPrefix(u.srv.URL, "https://") }

// startRelay builds the relay from settings as the program reads them and
// serves it on a free loopback port. It returns the listen address.
func startRelay(t *testing.T, env map[string]string) string {
	t.Helper()
	tu, err := goatUpstreamFromEnv(func(k string) string { return env[k] })
	if err != nil {
		t.Fatal(err)
	}
	env[loopbackListenEnv] = "127.0.0.1:0"
	listen, r, err := loopbackFromEnv(func(k string) string { return env[k] }, tu)
	if err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", listen)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- r.serve(ctx, ln) }()
	t.Cleanup(func() {
		cancel()
		_ = ln.Close()
		if err := <-done; err != nil {
			t.Errorf("serve: %v", err)
		}
	})
	return ln.Addr().String()
}

type fixture struct {
	dir                 string
	ca                  testCA
	relayCert, relayKey string
	bundle              string
}

func newFixture(t *testing.T) fixture {
	t.Helper()
	dir := t.TempDir()
	ca := newCA(t, "spire")
	cf, kf, _ := ca.svid(t, dir, "relay", relayID)
	bundle := filepath.Join(dir, "bundle.pem")
	if err := os.WriteFile(bundle, ca.pem, 0o600); err != nil {
		t.Fatal(err)
	}
	return fixture{dir, ca, cf, kf, bundle}
}

func (f fixture) env(upstreamAddr, id string) map[string]string {
	return map[string]string{
		loopbackUpstreamEnv: upstreamAddr,
		goatUpstreamCertEnv: f.relayCert,
		goatUpstreamKeyEnv:  f.relayKey,
		goatUpstreamCAEnv:   f.bundle,
		goatUpstreamIDsEnv:  upstreamAddr + "=" + id,
	}
}

func get(t *testing.T, addr, path string) (string, error) {
	t.Helper()
	c := &http.Client{Timeout: 10 * time.Second, Transport: &http.Transport{DisableKeepAlives: true}}
	resp, err := c.Get("http://" + addr + path)
	if err != nil {
		return "", err
	}
	defer resp.Body.Close()
	b, err := io.ReadAll(resp.Body)
	return string(b), err
}

// A plain HTTP request on the loopback address reaches the upstream over
// mutual TLS with the relay's SVID, on HTTP/1.1 although the upstream offers h2.
func TestRelayCarriesPlainHTTPOverMutualTLS(t *testing.T) {
	f := newFixture(t)
	_, _, hc := f.ca.svid(t, f.dir, "hydra", hydraID)
	up := newUpstream(t, f.ca, hc)
	addr := startRelay(t, f.env(up.addr(), hydraID))
	for i := 0; i < 3; i++ {
		body, err := get(t, addr, "/health/ready")
		if err != nil || body != "ready /health/ready" {
			t.Fatalf("request %d through the relay: %q, %v", i, body, err)
		}
	}
	if got := up.uri.Load(); got != relayID {
		t.Errorf("upstream saw client URI %v, want %s", got, relayID)
	}
	if got := up.proto.Load(); got != "http/1.1 HTTP/1.1" {
		t.Errorf("upstream negotiated %v, want http/1.1 HTTP/1.1", got)
	}
}

// The relay refuses an upstream whose certificate carries another SPIFFE ID,
// or chains to another CA: the client connection closes, nothing reaches the
// handler.
func TestRelayRefusesAnotherServer(t *testing.T) {
	f := newFixture(t)
	other := newCA(t, "other")
	_, _, wrongID := f.ca.svid(t, f.dir, "wrongid", "spiffe://example.org/not-hydra")
	_, _, otherCA := other.svid(t, f.dir, "otherca", hydraID)
	for name, cert := range map[string]tls.Certificate{"another SPIFFE ID": wrongID, "another CA": otherCA} {
		t.Run(name, func(t *testing.T) {
			up := newUpstream(t, f.ca, cert)
			addr := startRelay(t, f.env(up.addr(), hydraID))
			if body, err := get(t, addr, "/health/ready"); err == nil {
				t.Fatalf("request through the relay succeeded: %q", body)
			}
			if n := up.hits.Load(); n != 0 {
				t.Errorf("%d requests reached the upstream", n)
			}
		})
	}
}

// Mutation control: with the relay's certificate from a CA the upstream does
// not trust, the upstream refuses the handshake, so a success above is the
// relay's certificate at work.
func TestUpstreamRefusesAnUntrustedRelayCertificate(t *testing.T) {
	f := newFixture(t)
	_, _, hc := f.ca.svid(t, f.dir, "hydra", hydraID)
	up := newUpstream(t, newCA(t, "elsewhere"), hc)
	addr := startRelay(t, f.env(up.addr(), hydraID))
	if body, err := get(t, addr, "/"); err == nil {
		t.Fatalf("request succeeded: %q", body)
	}
	if n := up.hits.Load(); n != 0 {
		t.Errorf("%d requests reached the upstream", n)
	}
}

func TestFromEnvRefuses(t *testing.T) {
	f := newFixture(t)
	good := func() map[string]string {
		e := f.env("127.0.0.1:14445", hydraID)
		e[loopbackListenEnv] = "127.0.0.1:4445"
		return e
	}
	cases := map[string]func(map[string]string){
		"all addresses":        func(e map[string]string) { e[loopbackListenEnv] = "0.0.0.0:4445" },
		"a non-loopback IP":    func(e map[string]string) { e[loopbackListenEnv] = "192.0.2.10:4445" },
		"a host name":          func(e map[string]string) { e[loopbackListenEnv] = "localhost:4445" },
		"no listen address":    func(e map[string]string) { delete(e, loopbackListenEnv) },
		"no upstream":          func(e map[string]string) { delete(e, loopbackUpstreamEnv) },
		"upstream not listed":  func(e map[string]string) { e[goatUpstreamIDsEnv] = "hydra:4445=" + hydraID },
		"a second listed host": func(e map[string]string) { e[goatUpstreamIDsEnv] += ",kratos:4434=spiffe://example.org/kratos" },
		"no SVID settings": func(e map[string]string) {
			delete(e, goatUpstreamCertEnv)
			delete(e, goatUpstreamKeyEnv)
			delete(e, goatUpstreamCAEnv)
			delete(e, goatUpstreamIDsEnv)
		},
		"listen without a port": func(e map[string]string) { e[loopbackListenEnv] = "127.0.0.1" },
	}
	for name, mutate := range cases {
		t.Run(name, func(t *testing.T) {
			e := good()
			mutate(e)
			tu, err := goatUpstreamFromEnv(func(k string) string { return e[k] })
			if err != nil {
				t.Fatalf("SVID settings: %v", err)
			}
			if _, _, err := loopbackFromEnv(func(k string) string { return e[k] }, tu); err == nil {
				t.Fatal("accepted")
			}
		})
	}
	e := good()
	tu, err := goatUpstreamFromEnv(func(k string) string { return e[k] })
	if err != nil {
		t.Fatal(err)
	}
	listen, r, err := loopbackFromEnv(func(k string) string { return e[k] }, tu)
	if err != nil || listen != "127.0.0.1:4445" || r.upstream != "127.0.0.1:14445" || r.id != hydraID {
		t.Fatalf("good settings: %q %+v %v", listen, r, err)
	}
	e[loopbackListenEnv] = "[::1]:4445"
	if _, _, err := loopbackFromEnv(func(k string) string { return e[k] }, tu); err != nil {
		t.Fatalf("::1: %v", err)
	}
}
