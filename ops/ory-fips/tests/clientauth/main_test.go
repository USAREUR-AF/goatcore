package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"fmt"
	"io"
	"math/big"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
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
		SerialNumber:          big.NewInt(serial),
		Subject:               pkix.Name{CommonName: name},
		NotBefore:             time.Now().Add(-time.Hour),
		NotAfter:              time.Now().Add(time.Hour),
		IsCA:                  true,
		BasicConstraintsValid: true,
		KeyUsage:              x509.KeyUsageCertSign,
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	c, _ := x509.ParseCertificate(der)
	return testCA{c, key, pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})}
}

// leaf issues a certificate from ca with the given URI SANs and DNS name.
func (ca testCA) leaf(t *testing.T, uris []string, dns string, eku x509.ExtKeyUsage) tls.Certificate {
	t.Helper()
	key, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	serial++
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(serial),
		NotBefore:    time.Now().Add(-time.Hour),
		NotAfter:     time.Now().Add(time.Hour),
		KeyUsage:     x509.KeyUsageDigitalSignature,
		ExtKeyUsage:  []x509.ExtKeyUsage{eku},
	}
	if dns != "" {
		tmpl.DNSNames = []string{dns}
	}
	for _, s := range uris {
		u, _ := url.Parse(s)
		tmpl.URIs = append(tmpl.URIs, u)
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, ca.cert, &key.PublicKey, ca.key)
	if err != nil {
		t.Fatal(err)
	}
	return tls.Certificate{Certificate: [][]byte{der}, PrivateKey: key}
}

func writeFile(t *testing.T, path string, data []byte, mod time.Time) {
	t.Helper()
	if err := os.WriteFile(path, data, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.Chtimes(path, mod, mod); err != nil {
		t.Fatal(err)
	}
}

func TestFromEnv(t *testing.T) {
	dir := t.TempDir()
	good := filepath.Join(dir, "good.pem")
	writeFile(t, good, newCA(t, "ca").pem, time.Now())
	keyFile := filepath.Join(dir, "key.pem")
	writeFile(t, keyFile, pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: []byte{1}}), time.Now())
	junk := filepath.Join(dir, "junk.pem")
	writeFile(t, junk, append(newCA(t, "ca2").pem, []byte("not pem\n")...), time.Now())
	empty := filepath.Join(dir, "empty.pem")
	writeFile(t, empty, nil, time.Now())
	id := "spiffe://example.org/traefik"

	if a, err := goatClientAuthFromEnv("", "", nil); a != nil || err != nil {
		t.Fatalf("neither set: got %v, %v; want off", a, err)
	}
	for _, c := range []struct{ file, ids, want string }{
		{good, "", "set together"},
		{"", id, "set together"},
		{filepath.Join(dir, "missing.pem"), id, "no such file"},
		{empty, id, "no certificate"},
		{keyFile, id, "only CERTIFICATE blocks"},
		{junk, id, "not a PEM block"},
		{good, "https://example.org/traefik", "not spiffe://"},
		{good, "spiffe://example.org", "no workload path"},
		{good, "spiffe://example.org/", "no workload path"},
		{good, "spiffe://example.org/traefik/", "no workload path"},
		{good, "spiffe://example.org:8443/traefik", "not spiffe://"},
		{good, "spiffe://u@example.org/traefik", "not spiffe://"},
		{good, "spiffe://example.org/traefik?x=1", "query or fragment"},
		{good, "spiffe://example.org/traefik#x", "query or fragment"},
		{good, id + ",", "empty entry"},
	} {
		if _, err := goatClientAuthFromEnv(c.file, c.ids, nil); err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("FromEnv(%s, %q) = %v; want an error containing %q", filepath.Base(c.file), c.ids, err, c.want)
		}
	}
	a, err := goatClientAuthFromEnv(good, id+", spiffe://example.org/ui", nil)
	if err != nil || !a.ids[id] || !a.ids["spiffe://example.org/ui"] || len(a.ids) != 2 {
		t.Fatalf("FromEnv(good, two ids) = %v, %v", a, err)
	}

	// Port lists.
	for _, c := range []struct {
		file, ids string
		env       []string
		want      string
	}{
		{"", "", []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_4445=" + id}, "without"},
		{good, "", []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_4445=" + id}, "set together"},
		{good, id, []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_0=" + id}, "not a port"},
		{good, id, []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_65536=" + id}, "not a port"},
		{good, id, []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_04445=" + id}, "not a port"},
		{good, id, []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_+4445=" + id}, "not a port"},
		{good, id, []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_admin=" + id}, "not a port"},
		{good, id, []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_=" + id}, "not a port"},
		{good, id, []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_4445="}, "empty entry"},
		{good, id, []string{"GOAT_TLS_CLIENT_SPIFFE_IDS_4445=https://example.org/x"}, "GOAT_TLS_CLIENT_SPIFFE_IDS_4445"},
	} {
		if _, err := goatClientAuthFromEnv(c.file, c.ids, c.env); err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("FromEnv(%s, %q, %q) = %v; want an error containing %q", filepath.Base(c.file), c.ids, c.env, err, c.want)
		}
	}
	a, err = goatClientAuthFromEnv(good, id, []string{
		"PATH=/usr/bin",
		"GOAT_TLS_CLIENT_SPIFFE_IDS_4445=spiffe://example.org/console, spiffe://example.org/ui",
		"GOAT_TLS_CLIENT_SPIFFE_IDS_4434=spiffe://example.org/console",
	})
	if err != nil || len(a.portIDs) != 2 || len(a.portIDs[4445]) != 2 || !a.portIDs[4434]["spiffe://example.org/console"] || a.portIDs[4434][id] {
		t.Fatalf("FromEnv(good, id, two port lists) = %+v, %v", a, err)
	}
}

// server starts an HTTPS server built the way Kratos and Hydra build theirs
// (a GetCertificate configuration), with apply run on it, and returns its address.
func server(t *testing.T, a *goatClientAuth, serverCert tls.Certificate) string {
	t.Helper()
	return serverOn(t, listen(t), a, serverCert, nil)
}

func listen(t *testing.T) net.Listener {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	return ln
}

// serverOn is server on a listener opened before the settings were read, so
// that a port list can name its port, and with ticketKey, if given, as its
// session ticket key, so that two servers resume each other's sessions.
func serverOn(t *testing.T, ln net.Listener, a *goatClientAuth, serverCert tls.Certificate, ticketKey *[32]byte) string {
	t.Helper()
	srv := &http.Server{
		Handler: http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { _, _ = io.WriteString(w, "ok") }),
		TLSConfig: &tls.Config{
			GetCertificate: func(*tls.ClientHelloInfo) (*tls.Certificate, error) { return &serverCert, nil },
			MinVersion:     tls.VersionTLS12,
		},
		ErrorLog: nil,
	}
	if ticketKey != nil {
		srv.TLSConfig.SetSessionTicketKeys([][32]byte{*ticketKey})
	}
	a.apply(srv)
	go func() { _ = srv.ServeTLS(ln, "", "") }()
	t.Cleanup(func() { _ = srv.Close() })
	return ln.Addr().String()
}

func get(addr string, roots *x509.CertPool, cert *tls.Certificate, cache tls.ClientSessionCache, version uint16) error {
	_, err := getResumed(addr, roots, cert, cache, version)
	return err
}

// getResumed also says whether the connection resumed a session.
func getResumed(addr string, roots *x509.CertPool, cert *tls.Certificate, cache tls.ClientSessionCache, version uint16) (bool, error) {
	cfg := &tls.Config{RootCAs: roots, ServerName: "backend.example.org", ClientSessionCache: cache, MinVersion: version, MaxVersion: version}
	if cert != nil {
		cfg.Certificates = []tls.Certificate{*cert}
	}
	c := &http.Client{Transport: &http.Transport{TLSClientConfig: cfg, DisableKeepAlives: true, ForceAttemptHTTP2: true}, Timeout: 10 * time.Second}
	resp, err := c.Get("https://" + addr + "/")
	if err != nil {
		return false, err
	}
	defer resp.Body.Close()
	b, _ := io.ReadAll(resp.Body)
	if string(b) != "ok" {
		return false, io.ErrUnexpectedEOF
	}
	return resp.TLS != nil && resp.TLS.DidResume, nil
}

func TestHandshakes(t *testing.T) {
	for _, v := range []uint16{tls.VersionTLS13, tls.VersionTLS12} {
		t.Run(tls.VersionName(v), func(t *testing.T) { handshakes(t, v) })
	}
}

func handshakes(t *testing.T, version uint16) {
	dir := t.TempDir()
	bundle := filepath.Join(dir, "bundle.pem")
	clientCA, otherCA, serverCA := newCA(t, "client ca"), newCA(t, "other ca"), newCA(t, "server ca")
	t0 := time.Now().Add(-time.Minute)
	writeFile(t, bundle, clientCA.pem, t0)
	id := "spiffe://example.org/traefik"
	a, err := goatClientAuthFromEnv(bundle, id, nil)
	if err != nil {
		t.Fatal(err)
	}
	addr := server(t, a, serverCA.leaf(t, nil, "backend.example.org", x509.ExtKeyUsageServerAuth))
	roots := x509.NewCertPool()
	roots.AddCert(serverCA.cert)

	good := clientCA.leaf(t, []string{id}, "", x509.ExtKeyUsageClientAuth)
	for name, c := range map[string]*tls.Certificate{
		"no client certificate":     nil,
		"another CA":                ptr(otherCA.leaf(t, []string{id}, "", x509.ExtKeyUsageClientAuth)),
		"two URI SANs":              ptr(clientCA.leaf(t, []string{id, "spiffe://example.org/other"}, "", x509.ExtKeyUsageClientAuth)),
		"no URI SAN":                ptr(clientCA.leaf(t, nil, "traefik.example.org", x509.ExtKeyUsageClientAuth)),
		"an ID not in the list":     ptr(clientCA.leaf(t, []string{"spiffe://example.org/other"}, "", x509.ExtKeyUsageClientAuth)),
		"a server-only certificate": ptr(clientCA.leaf(t, []string{id}, "", x509.ExtKeyUsageServerAuth)),
	} {
		if err := get(addr, roots, c, nil, version); err == nil {
			t.Errorf("%s: connected; want refused", name)
		}
	}
	if err := get(addr, roots, &good, nil, version); err != nil {
		t.Fatalf("allowed ID: %v", err)
	}

	// A resumable session, then the bundle rotated to another CA: the new
	// CA's certificate connects without a restart, the old one is refused, and
	// so is a resumption of the old session.
	cache := tls.NewLRUClientSessionCache(4)
	if err := get(addr, roots, &good, cache, version); err != nil {
		t.Fatalf("first connection for resumption: %v", err)
	}
	if resumed, err := getResumed(addr, roots, &good, cache, version); err != nil || !resumed {
		t.Fatalf("second connection: resumed %v, %v; want a resumed session", resumed, err)
	}
	writeFile(t, bundle, otherCA.pem, t0.Add(30*time.Second))
	rotated := otherCA.leaf(t, []string{id}, "", x509.ExtKeyUsageClientAuth)
	if err := get(addr, roots, &rotated, nil, version); err != nil {
		t.Fatalf("new CA, first connection after rotation: %v", err)
	}
	if err := get(addr, roots, &good, cache, version); err == nil {
		t.Errorf("resumed session after its CA left the bundle: connected; want refused")
	}
	if err := get(addr, roots, &good, nil, version); err == nil {
		t.Errorf("old CA after rotation: connected; want refused")
	}

	// A bundle that cannot be read leaves the last good one in use.
	writeFile(t, bundle, []byte("broken\n"), t0.Add(40*time.Second))
	if err := get(addr, roots, &rotated, nil, version); err != nil {
		t.Fatalf("after a broken bundle, the last good one: %v", err)
	}
}

// TestTwoListeners: one process, two servers with their own certificates, as
// Kratos's public and admin servers and Hydra's servers are. Each listener
// presents its own certificate, and both require the client certificate.
func TestTwoListeners(t *testing.T) {
	dir := t.TempDir()
	bundle := filepath.Join(dir, "bundle.pem")
	clientCA, serverCA := newCA(t, "client ca"), newCA(t, "server ca")
	writeFile(t, bundle, clientCA.pem, time.Now().Add(-time.Minute))
	id := "spiffe://example.org/traefik"
	a, err := goatClientAuthFromEnv(bundle, id, nil)
	if err != nil {
		t.Fatal(err)
	}
	names := []string{"public.example.org", "admin.example.org"}
	addrs := map[string]string{}
	for _, n := range names {
		addrs[n] = server(t, a, serverCA.leaf(t, nil, n, x509.ExtKeyUsageServerAuth))
	}
	roots := x509.NewCertPool()
	roots.AddCert(serverCA.cert)
	good := clientCA.leaf(t, []string{id}, "", x509.ExtKeyUsageClientAuth)
	for _, n := range names {
		for range 2 { // the second handshake uses the configuration built by the first
			c, err := tls.Dial("tcp", addrs[n], &tls.Config{RootCAs: roots, ServerName: n, Certificates: []tls.Certificate{good}})
			if err != nil {
				t.Fatalf("listener for %s: %v", n, err)
			}
			got := c.ConnectionState().PeerCertificates[0].DNSNames
			_ = c.Close()
			if len(got) != 1 || got[0] != n {
				t.Fatalf("listener for %s presented %v", n, got)
			}
		}
		if err := get(addrs[n], roots, nil, nil, tls.VersionTLS13); err == nil {
			t.Errorf("listener for %s: connected without a client certificate; want refused", n)
		}
	}
}

// TestPortLists: two servers of one process, one on a port with a list of
// its own. Each takes its own list, the configuration built for the first
// handshake keeps it, and a session resumed on the other port is held to
// that port's list. The two servers share a session ticket key, so a session
// does resume across them: an ID on both lists shows it.
func TestPortLists(t *testing.T) {
	for _, v := range []uint16{tls.VersionTLS13, tls.VersionTLS12} {
		t.Run(tls.VersionName(v), func(t *testing.T) { portLists(t, v) })
	}
}

func portLists(t *testing.T, version uint16) {
	dir := t.TempDir()
	bundle := filepath.Join(dir, "bundle.pem")
	clientCA, serverCA := newCA(t, "client ca"), newCA(t, "server ca")
	writeFile(t, bundle, clientCA.pem, time.Now().Add(-time.Minute))
	front, console, both := "spiffe://example.org/traefik", "spiffe://example.org/console", "spiffe://example.org/both"
	mainLn, ownLn := listen(t), listen(t)
	ownPort := ownLn.Addr().(*net.TCPAddr).Port
	a, err := goatClientAuthFromEnv(bundle, front+","+both, []string{fmt.Sprintf("GOAT_TLS_CLIENT_SPIFFE_IDS_%d=%s,%s", ownPort, console, both)})
	if err != nil {
		t.Fatal(err)
	}
	// One server certificate for both, as one cache entry, so the client
	// offers the session from one port to the other.
	cert := serverCA.leaf(t, nil, "backend.example.org", x509.ExtKeyUsageServerAuth)
	var key [32]byte
	_, _ = rand.Read(key[:])
	mainAddr, ownAddr := serverOn(t, mainLn, a, cert, &key), serverOn(t, ownLn, a, cert, &key)
	roots := x509.NewCertPool()
	roots.AddCert(serverCA.cert)
	frontCert := clientCA.leaf(t, []string{front}, "", x509.ExtKeyUsageClientAuth)
	consoleCert := clientCA.leaf(t, []string{console}, "", x509.ExtKeyUsageClientAuth)
	bothCert := clientCA.leaf(t, []string{both}, "", x509.ExtKeyUsageClientAuth)

	for range 2 { // the second round uses the configurations built by the first
		for _, c := range []struct {
			addr, name string
			cert       *tls.Certificate
			ok         bool
		}{
			{mainAddr, "main port, listed ID", &frontCert, true},
			{mainAddr, "main port, the other port's ID", &consoleCert, false},
			{ownAddr, "own port, its ID", &consoleCert, true},
			{ownAddr, "own port, the main list's ID", &frontCert, false},
			{ownAddr, "own port, no certificate", nil, false},
		} {
			if err := get(c.addr, roots, c.cert, nil, version); (err == nil) != c.ok {
				t.Errorf("%s: error %v; want connected %v", c.name, err, c.ok)
			}
		}
	}

	shared := tls.NewLRUClientSessionCache(4)
	if err := get(mainAddr, roots, &bothCert, shared, version); err != nil {
		t.Fatalf("ID on both lists, main port: %v", err)
	}
	if resumed, err := getResumed(ownAddr, roots, &bothCert, shared, version); err != nil || !resumed {
		t.Fatalf("ID on both lists, main port's session on the own port: resumed %v, %v; want a resumed session", resumed, err)
	}

	cache := tls.NewLRUClientSessionCache(4)
	if err := get(mainAddr, roots, &frontCert, cache, version); err != nil {
		t.Fatalf("first connection for resumption: %v", err)
	}
	if resumed, err := getResumed(mainAddr, roots, &frontCert, cache, version); err != nil || !resumed {
		t.Fatalf("main port again: resumed %v, %v; want a resumed session", resumed, err)
	}
	if err := get(ownAddr, roots, &frontCert, cache, version); err == nil {
		t.Errorf("main port's session offered to the own port: connected; want refused")
	}
}

// TestHTTP2: a listener with client auth still offers h2, and a request runs
// over HTTP/2.
func TestHTTP2(t *testing.T) {
	dir := t.TempDir()
	bundle := filepath.Join(dir, "bundle.pem")
	clientCA, serverCA := newCA(t, "client ca"), newCA(t, "server ca")
	writeFile(t, bundle, clientCA.pem, time.Now().Add(-time.Minute))
	id := "spiffe://example.org/traefik"
	a, err := goatClientAuthFromEnv(bundle, id, nil)
	if err != nil {
		t.Fatal(err)
	}
	addr := server(t, a, serverCA.leaf(t, nil, "backend.example.org", x509.ExtKeyUsageServerAuth))
	roots := x509.NewCertPool()
	roots.AddCert(serverCA.cert)
	good := clientCA.leaf(t, []string{id}, "", x509.ExtKeyUsageClientAuth)
	cfg := &tls.Config{RootCAs: roots, ServerName: "backend.example.org", Certificates: []tls.Certificate{good}}
	c := &http.Client{Transport: &http.Transport{TLSClientConfig: cfg, ForceAttemptHTTP2: true}, Timeout: 10 * time.Second}
	t.Cleanup(c.CloseIdleConnections)
	resp, err := c.Get("https://" + addr + "/")
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.ProtoMajor != 2 {
		t.Fatalf("request ran over %s; want HTTP/2", resp.Proto)
	}
}

// TestApplyWhileReloading: apply on a new server while a server already
// serving reads the rotated bundle. Run with -race: apply reads the pool that
// currentPool replaces.
func TestApplyWhileReloading(t *testing.T) {
	dir := t.TempDir()
	bundle := filepath.Join(dir, "bundle.pem")
	ca := newCA(t, "client ca")
	t0 := time.Now().Add(-time.Hour)
	writeFile(t, bundle, ca.pem, t0)
	a, err := goatClientAuthFromEnv(bundle, "spiffe://example.org/traefik", nil)
	if err != nil {
		t.Fatal(err)
	}
	for i := 1; i <= 20; i++ {
		writeFile(t, bundle, ca.pem, t0.Add(time.Duration(i)*time.Second))
		done := make(chan struct{})
		go func() { defer close(done); a.currentPool() }()
		a.apply(&http.Server{})
		<-done
	}
}

func ptr(c tls.Certificate) *tls.Certificate { return &c }
