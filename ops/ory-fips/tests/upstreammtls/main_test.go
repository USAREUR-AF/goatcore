package httpx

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

// svid issues an SVID-shaped certificate: the given URI SANs and DNS name,
// usable for server and client auth, as SPIRE issues them. It returns the
// certificate and key as PEM and as a tls.Certificate.
func (ca testCA) svid(t *testing.T, uris []string, dns string) (certPEM, keyPEM []byte, c tls.Certificate) {
	t.Helper()
	key, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	serial++
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(serial),
		NotBefore:    time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
		KeyUsage:    x509.KeyUsageDigitalSignature,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth, x509.ExtKeyUsageClientAuth},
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
	kder, _ := x509.MarshalPKCS8PrivateKey(key)
	certPEM = pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
	keyPEM = pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: kder})
	c, err = tls.X509KeyPair(certPEM, keyPEM)
	if err != nil {
		t.Fatal(err)
	}
	return certPEM, keyPEM, c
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

type files struct{ cert, key, ca string }

// writeSVID writes the client's SVID, key and bundle with modification time mod.
func writeSVID(t *testing.T, f files, ca testCA, bundle []byte, id string, mod time.Time) {
	t.Helper()
	c, k, _ := ca.svid(t, []string{id}, "")
	writeFile(t, f.cert, c, mod)
	writeFile(t, f.key, k, mod)
	writeFile(t, f.ca, bundle, mod)
}

func env(m map[string]string) func(string) string { return func(k string) string { return m[k] } }

func TestFromEnv(t *testing.T) {
	dir := t.TempDir()
	ca := newCA(t, "ca")
	f := files{filepath.Join(dir, "svid.pem"), filepath.Join(dir, "svid-key.pem"), filepath.Join(dir, "bundle.pem")}
	writeSVID(t, f, ca, ca.pem, "spiffe://example.org/kratos", time.Now())
	id := "hydra:4445=spiffe://example.org/hydra"
	full := func(ids string) map[string]string {
		return map[string]string{goatUpstreamCertEnv: f.cert, goatUpstreamKeyEnv: f.key, goatUpstreamCAEnv: f.ca, goatUpstreamIDsEnv: ids}
	}

	if u, err := goatUpstreamFromEnv(env(nil)); u != nil || err != nil {
		t.Fatalf("none set: %v, %v; want off", u, err)
	}
	partial := full(id)
	delete(partial, goatUpstreamKeyEnv)
	if _, err := goatUpstreamFromEnv(env(partial)); err == nil || !strings.Contains(err.Error(), "without "+goatUpstreamKeyEnv) {
		t.Errorf("three of four: %v", err)
	}
	for _, c := range []struct{ ids, want string }{
		{"hydra:4445", "not host:port=SPIFFE ID"},
		{"hydra=spiffe://example.org/hydra", "not host:port"},
		{":4445=spiffe://example.org/hydra", "not host:port"},
		{"hydra:0=spiffe://example.org/hydra", "not host:port"},
		{"hydra:04445=spiffe://example.org/hydra", "not host:port"},
		{"hydra:65536=spiffe://example.org/hydra", "not host:port"},
		{"hydra:4445=https://example.org/hydra", "not spiffe://"},
		{"hydra:4445=spiffe://example.org", "no workload path"},
		{"hydra:4445=spiffe://example.org/hydra?x", "query or fragment"},
		{id + ",", "not host:port=SPIFFE ID"},
		{id + "," + id, "listed twice"},
	} {
		if _, err := goatUpstreamFromEnv(env(full(c.ids))); err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("ids %q: %v; want an error containing %q", c.ids, err, c.want)
		}
	}
	missing := full(id)
	missing[goatUpstreamCAEnv] = filepath.Join(dir, "missing.pem")
	if _, err := goatUpstreamFromEnv(env(missing)); err == nil {
		t.Errorf("missing bundle: started")
	}
	notPEM := filepath.Join(dir, "junk.pem")
	writeFile(t, notPEM, []byte("junk\n"), time.Now())
	junk := full(id)
	junk[goatUpstreamCAEnv] = notPEM
	if _, err := goatUpstreamFromEnv(env(junk)); err == nil || !strings.Contains(err.Error(), "no certificate") {
		t.Errorf("bundle with no certificate: %v", err)
	}
	wrongKey := full(id)
	wrongKey[goatUpstreamKeyEnv] = f.cert
	if _, err := goatUpstreamFromEnv(env(wrongKey)); err == nil {
		t.Errorf("certificate as key: started")
	}
	u, err := goatUpstreamFromEnv(env(full(id + ", 127.0.0.1:4433=spiffe://example.org/kratos")))
	if err != nil || len(u.ids) != 2 || u.ids["hydra:4445"] != "spiffe://example.org/hydra" || u.ids["127.0.0.1:4433"] != "spiffe://example.org/kratos" {
		t.Fatalf("two entries: %+v, %v", u, err)
	}
}

// backend is an HTTPS server that requires a client certificate from
// clientCA, presents cert, and answers with the client's URI SAN.
func backend(t *testing.T, clientCA *x509.CertPool, cert tls.Certificate) *httptest.Server {
	t.Helper()
	s := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.WriteString(w, r.TLS.PeerCertificates[0].URIs[0].String())
	}))
	s.EnableHTTP2 = true
	s.TLS = &tls.Config{Certificates: []tls.Certificate{cert}, ClientAuth: tls.RequireAndVerifyClientCert, ClientCAs: clientCA}
	s.StartTLS()
	t.Cleanup(s.Close)
	return s
}

func transport(u *goatUpstream) (*http.Transport, *atomic.Int32) {
	d := &net.Dialer{Timeout: 5 * time.Second}
	var dials atomic.Int32
	t := &http.Transport{DialContext: d.DialContext, ForceAttemptHTTP2: true, TLSHandshakeTimeout: 5 * time.Second}
	goatUpstreamMTLSWith(t, u)
	// Replaced after goatUpstreamMTLS, as ory/x's tcp4 transports replace it:
	// the dialer used must be this one.
	t.DialContext = func(ctx context.Context, network, addr string) (net.Conn, error) {
		dials.Add(1)
		return d.DialContext(ctx, network, addr)
	}
	return t, &dials
}

func call(t *http.Transport, rawURL string) (string, *http.Response, error) {
	c := &http.Client{Transport: t, Timeout: 10 * time.Second}
	resp, err := c.Get(rawURL)
	if err != nil {
		return "", nil, err
	}
	defer resp.Body.Close()
	b, err := io.ReadAll(resp.Body)
	return string(b), resp, err
}

func hostport(s *httptest.Server) string { return strings.TrimPrefix(s.URL, "https://") }

func TestCalls(t *testing.T) {
	dir := t.TempDir()
	spireCA, otherCA := newCA(t, "spire ca"), newCA(t, "other ca")
	f := files{filepath.Join(dir, "svid.pem"), filepath.Join(dir, "svid-key.pem"), filepath.Join(dir, "bundle.pem")}
	t0 := time.Now().Add(-time.Minute)
	kratos, hydraID := "spiffe://example.org/kratos", "spiffe://example.org/hydra"
	writeSVID(t, f, spireCA, spireCA.pem, kratos, t0)

	clients := x509.NewCertPool()
	clients.AddCert(spireCA.cert)
	_, _, hydraCert := spireCA.svid(t, []string{hydraID}, "hydra")
	_, _, impostorCert := spireCA.svid(t, []string{"spiffe://example.org/other"}, "hydra")
	_, _, foreignCert := otherCA.svid(t, []string{hydraID}, "hydra")
	_, _, twoURIs := spireCA.svid(t, []string{hydraID, "spiffe://example.org/other"}, "hydra")
	hydra := backend(t, clients, hydraCert)
	impostor := backend(t, clients, impostorCert)
	foreign := backend(t, clients, foreignCert)
	two := backend(t, clients, twoURIs)
	unlisted := backend(t, clients, hydraCert)

	u, err := goatUpstreamFromEnv(env(map[string]string{
		goatUpstreamCertEnv: f.cert, goatUpstreamKeyEnv: f.key, goatUpstreamCAEnv: f.ca,
		goatUpstreamIDsEnv: strings.Join([]string{
			hostport(hydra) + "=" + hydraID, hostport(impostor) + "=" + hydraID,
			hostport(foreign) + "=" + hydraID, hostport(two) + "=" + hydraID,
		}, ","),
	}))
	if err != nil {
		t.Fatal(err)
	}
	tr, dials := transport(u)
	t.Cleanup(tr.CloseIdleConnections)

	got, resp, err := call(tr, hydra.URL)
	if err != nil {
		t.Fatalf("listed host: %v", err)
	}
	if got != kratos {
		t.Errorf("listed host saw client %q; want %q", got, kratos)
	}
	if resp.ProtoMajor != 2 || resp.TLS.Version != tls.VersionTLS13 {
		t.Errorf("listed host: %s over %s; want HTTP/2 over TLS 1.3", resp.Proto, tls.VersionName(resp.TLS.Version))
	}
	if dials.Load() == 0 {
		t.Errorf("the transport's DialContext, replaced after goatUpstreamMTLS, was not used")
	}
	for name, s := range map[string]*httptest.Server{
		"server with another SPIFFE ID":    impostor,
		"server from a CA not in bundle":   foreign,
		"server with two URI SANs":         two,
		"unlisted host, unknown to system": unlisted,
	} {
		if _, _, err := call(tr, s.URL); err == nil {
			t.Errorf("%s: connected; want refused", name)
		}
	}

	// An unlisted host is verified as before, with the transport's own TLS
	// configuration, and is given no client certificate.
	roots := x509.NewCertPool()
	roots.AddCert(spireCA.cert)
	tr.TLSClientConfig = &tls.Config{RootCAs: roots, ServerName: "hydra"}
	if _, _, err := call(tr, unlisted.URL); err == nil || !strings.Contains(err.Error(), "certificate") {
		t.Errorf("unlisted host with its roots configured: %v; want refused for want of a client certificate", err)
	}
	open := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.WriteString(w, strings.Repeat("x", len(r.TLS.PeerCertificates)))
	}))
	open.TLS = &tls.Config{Certificates: []tls.Certificate{hydraCert}, ClientAuth: tls.RequestClientCert}
	open.StartTLS()
	t.Cleanup(open.Close)
	if got, _, err := call(tr, open.URL); err != nil || got != "" {
		t.Errorf("unlisted host that asks for a certificate: %q, %v; want no client certificate", got, err)
	}

	// Rotation: a new SVID and bundle from another CA are used at the next
	// call without a restart, and a broken set leaves the last good one.
	tr.CloseIdleConnections()
	writeSVID(t, f, otherCA, otherCA.pem, kratos, t0.Add(30*time.Second))
	otherClients := x509.NewCertPool()
	otherClients.AddCert(otherCA.cert)
	_, _, rotatedServer := otherCA.svid(t, []string{hydraID}, "hydra")
	hydra2 := backend(t, otherClients, rotatedServer)
	u.ids[hostport(hydra2)] = hydraID
	if got, _, err := call(tr, hydra2.URL); err != nil || got != kratos {
		t.Fatalf("after rotation: %q, %v", got, err)
	}
	if _, _, err := call(tr, hydra.URL); err == nil {
		t.Errorf("after rotation, the server from the old CA: connected; want refused")
	}
	tr.CloseIdleConnections()
	writeFile(t, f.key, []byte("broken\n"), t0.Add(40*time.Second))
	if got, _, err := call(tr, hydra2.URL); err != nil || got != kratos {
		t.Errorf("after a broken key, the last good SVID: %q, %v", got, err)
	}
}

// TestOff: with no setting, the transport is left as it was.
func TestOff(t *testing.T) {
	tr := &http.Transport{}
	goatUpstreamMTLSWith(tr, nil)
	if tr.DialTLSContext != nil {
		t.Fatal("DialTLSContext set with no settings")
	}
}
