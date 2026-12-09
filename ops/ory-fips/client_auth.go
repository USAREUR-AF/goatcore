// Copied into the root of the Kratos and Hydra source trees by
// ops/ory-fips/Dockerfile and compiled into their main package, with
// client_auth_hook.go, which connects it to github.com/ory/graceful.
//
// Client certificates on the TLS listeners (row 7 of
// docs/design/validated-encryption-every-hop.md: the front door presents its
// SPIFFE certificate to a backend that acts on identity). Neither program has
// a setting for it, so two environment variables give it:
//
//	GOAT_TLS_CLIENT_CA_FILE     PEM bundle of the CAs a client certificate must chain to
//	GOAT_TLS_CLIENT_SPIFFE_IDS  comma-separated SPIFFE IDs a client may present,
//	                            for example spiffe://example.org/traefik
//
// With both set, a listener can be given its own list, keyed by the port it
// listens on:
//
//	GOAT_TLS_CLIENT_SPIFFE_IDS_<port>  the IDs a client may present to the
//	                                   listener on <port>, in place of the list above
//
// A handshake takes the list of the port the connection arrived on; a port
// with no list of its own takes GOAT_TLS_CLIENT_SPIFFE_IDS. A port list set
// without the two above, a port that is not a decimal number from 1 to 65535
// with no leading zero, or an empty port list: the program refuses to start.
//
// Neither set: nothing changes. Both set: every TLS listener of the program
// requires and verifies a client certificate (tls.RequireAndVerifyClientCert)
// against the bundle, and accepts it only when it carries exactly one URI SAN
// and that URI is one of the listed IDs. One set without the other, a listed
// ID that is not a SPIFFE ID, or a bundle that cannot be read or holds no
// certificate: the program refuses to start.
//
// The bundle is read again when its modification time or size changes, at
// the next handshake, so a rotated bundle takes effect without a restart. A
// new bundle that cannot be read leaves the last good one in use and is
// reported once on standard error. crypto/tls verifies a resumed session's
// client chain against the bundle in use too, so a resumed session ends with
// the CA that issued its certificate.
//
// The check applies to listeners that serve TLS. These serve plain HTTP and
// take no client certificate with both settings set, as upstream builds them
// (Kratos v1.3.1, Hydra v2.3.0):
//
//   - Kratos's public or admin server with no TLS certificate configured
//     (serve.public.tls, serve.admin.tls): it has no certificate to serve TLS
//     with, so it calls Serve, not ServeTLS (cmd/daemon/serve.go).
//   - Kratos's courier metrics server (kratos courier watch
//     --expose-metrics-port): always plain, for Prometheus scrapes, a
//     monitoring hop of row 10 (cmd/courier/watch.go).
//   - A Hydra interface listening on a Unix socket (serve.public.host or
//     serve.admin.host set to unix:<path>): always plain, a local socket
//     guarded by its file mode and owner, with no network hop
//     (cmd/server/handler.go).
//   - A Hydra interface with TLS disabled (serve.tls.enabled false, or no
//     certificate for it): plain (cmd/server/handler.go).
//
// HTTP/2 is offered as before: net/http adds h2 and http/1.1 to the server's
// own TLS configuration when ServeTLS starts, before the first handshake
// clones it.

package main

import (
	"crypto/tls"
	"crypto/x509"
	"encoding/pem"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	goatClientCAFileEnv = "GOAT_TLS_CLIENT_CA_FILE"
	goatClientIDsEnv    = "GOAT_TLS_CLIENT_SPIFFE_IDS"
	goatClientIDsPort   = goatClientIDsEnv + "_" // + <port>
)

type goatClientAuth struct {
	caFile  string
	ids     map[string]bool
	portIDs map[int]map[string]bool // lists of their own, by listening port

	mu       sync.Mutex
	pool     *x509.CertPool
	modTime  time.Time
	size     int64
	reported string // the last reload error written to standard error
}

// goatListener is one server's share: Kratos's public and admin servers, and
// each of Hydra's, keep their own TLS configuration (their own certificate
// among it); the IDs and the bundle are the process's.
type goatListener struct {
	a *goatClientAuth

	mu      sync.Mutex
	base    *tls.Config
	cfgPool *x509.CertPool      // the pool the configurations in cfgs were built with
	cfgs    map[int]*tls.Config // by port with a list of its own; 0 for the rest
}

// goatClientAuthFromEnv returns nil and no error when no setting is given,
// and an error when the settings cannot be used. environ is the process
// environment, as os.Environ gives it, for the port lists.
func goatClientAuthFromEnv(caFile, idList string, environ []string) (*goatClientAuth, error) {
	portLists := map[string]string{}
	for _, kv := range environ {
		if k, v, ok := strings.Cut(kv, "="); ok && strings.HasPrefix(k, goatClientIDsPort) {
			portLists[k] = v
		}
	}
	if caFile == "" && idList == "" {
		if len(portLists) > 0 {
			return nil, fmt.Errorf("%s<port> is set without %s and %s", goatClientIDsPort, goatClientCAFileEnv, goatClientIDsEnv)
		}
		return nil, nil
	}
	if caFile == "" || idList == "" {
		return nil, fmt.Errorf("%s and %s are set together or not at all", goatClientCAFileEnv, goatClientIDsEnv)
	}
	ids, err := goatParseIDList(goatClientIDsEnv, idList)
	if err != nil {
		return nil, err
	}
	a := &goatClientAuth{caFile: caFile, ids: ids, portIDs: map[int]map[string]bool{}}
	for k, v := range portLists {
		p := strings.TrimPrefix(k, goatClientIDsPort)
		port, err := strconv.Atoi(p)
		if err != nil || port < 1 || port > 65535 || strconv.Itoa(port) != p {
			return nil, fmt.Errorf("%s: %q is not a port from 1 to 65535", k, p)
		}
		if a.portIDs[port], err = goatParseIDList(k, v); err != nil {
			return nil, err
		}
	}
	pool, mod, size, err := goatReadCABundle(caFile)
	if err != nil {
		return nil, fmt.Errorf("%s: %v", goatClientCAFileEnv, err)
	}
	a.pool, a.modTime, a.size = pool, mod, size
	return a, nil
}

// goatParseIDList reads a comma-separated list of SPIFFE IDs; name is the
// setting it came from, for the error.
func goatParseIDList(name, list string) (map[string]bool, error) {
	ids := map[string]bool{}
	for _, s := range strings.Split(list, ",") {
		s = strings.TrimSpace(s)
		if err := goatCheckSPIFFEID(s); err != nil {
			return nil, fmt.Errorf("%s: %q: %v", name, s, err)
		}
		ids[s] = true
	}
	return ids, nil
}

// goatCheckSPIFFEID accepts spiffe://<trust domain>/<path> with nothing else.
func goatCheckSPIFFEID(s string) error {
	u, err := url.Parse(s)
	switch {
	case s == "":
		return errors.New("empty entry")
	case err != nil:
		return err
	case u.Scheme != "spiffe" || u.Host == "" || u.Port() != "" || u.User != nil:
		return errors.New("not spiffe://<trust domain>/<path>")
	case u.Path == "" || u.Path == "/" || strings.HasSuffix(u.Path, "/"):
		return errors.New("no workload path")
	case u.RawQuery != "" || u.Fragment != "" || strings.Contains(s, "#") || strings.Contains(s, "?"):
		return errors.New("query or fragment")
	case u.String() != s:
		return errors.New("not in canonical form")
	}
	return nil
}

// goatReadCABundle reads a PEM file of CERTIFICATE blocks. Any other block, a
// certificate that does not parse, or no certificate at all is an error.
func goatReadCABundle(path string) (*x509.CertPool, time.Time, int64, error) {
	fi, err := os.Stat(path)
	if err != nil {
		return nil, time.Time{}, 0, err
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, time.Time{}, 0, err
	}
	pool := x509.NewCertPool()
	n := 0
	for rest := data; ; {
		var b *pem.Block
		b, rest = pem.Decode(rest)
		if b == nil {
			if strings.TrimSpace(string(rest)) != "" {
				return nil, time.Time{}, 0, errors.New("text that is not a PEM block")
			}
			break
		}
		if b.Type != "CERTIFICATE" {
			return nil, time.Time{}, 0, fmt.Errorf("a %s block; only CERTIFICATE blocks belong in the bundle", b.Type)
		}
		c, err := x509.ParseCertificate(b.Bytes)
		if err != nil {
			return nil, time.Time{}, 0, fmt.Errorf("certificate %d: %v", n+1, err)
		}
		pool.AddCert(c)
		n++
	}
	if n == 0 {
		return nil, time.Time{}, 0, errors.New("no certificate")
	}
	return pool, fi.ModTime(), fi.Size(), nil
}

// currentPool reads the bundle again when the file changed, and returns the
// pool in use.
func (a *goatClientAuth) currentPool() *x509.CertPool {
	a.mu.Lock()
	defer a.mu.Unlock()
	fi, err := os.Stat(a.caFile)
	if err == nil && fi.ModTime().Equal(a.modTime) && fi.Size() == a.size {
		return a.pool
	}
	pool, mod, size, err := goatReadCABundle(a.caFile)
	if err != nil {
		if msg := err.Error(); msg != a.reported {
			fmt.Fprintf(os.Stderr, "goat TLS client auth: %s could not be read again, the previous bundle stays in use: %v\n", a.caFile, err)
			a.reported = msg
		}
		return a.pool
	}
	a.pool, a.modTime, a.size, a.reported = pool, mod, size, ""
	fmt.Fprintf(os.Stderr, "goat TLS client auth: %s read again\n", a.caFile)
	return a.pool
}

// goatLocalPort is the port the connection arrived on, or 0 when it is not
// a TCP connection.
func goatLocalPort(hello *tls.ClientHelloInfo) int {
	if hello == nil || hello.Conn == nil {
		return 0
	}
	if addr, ok := hello.Conn.LocalAddr().(*net.TCPAddr); ok {
		return addr.Port
	}
	return 0
}

// configFor returns the listener's configuration with the pool in use and
// the ID list of the connection's port, built once per pool and port.
func (l *goatListener) configFor(hello *tls.ClientHelloInfo) (*tls.Config, error) {
	pool := l.a.currentPool()
	port, ids := goatLocalPort(hello), l.a.ids
	if p, ok := l.a.portIDs[port]; ok {
		ids = p
	} else {
		port = 0
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.cfgs == nil || l.cfgPool != pool {
		l.cfgs, l.cfgPool = map[int]*tls.Config{}, pool
	}
	if l.cfgs[port] == nil {
		c := l.base.Clone()
		c.GetConfigForClient = nil
		c.ClientCAs = pool
		c.VerifyConnection = l.a.verifier(ids)
		// With HTTP/2 on, net/http has added h2 and http/1.1 to the server's
		// configuration, which this is cloned from. With HTTP/2 off it adds
		// http/1.1 only to its own copy, so it is added here.
		if !slices.Contains(c.NextProtos, "http/1.1") {
			c.NextProtos = append(c.NextProtos, "http/1.1")
		}
		l.cfgs[port] = c
	}
	return l.cfgs[port], nil
}

// verifier accepts a connection whose client certificate carries exactly one
// URI SAN that is in ids. The chain is verified by crypto/tls against
// ClientCAs, the bundle in use, on every handshake and again on a resumed
// session, and this check runs on a resumed session too, so a session
// resumed on another port is held to that port's list.
func (a *goatClientAuth) verifier(ids map[string]bool) func(tls.ConnectionState) error {
	return func(cs tls.ConnectionState) error {
		if len(cs.PeerCertificates) == 0 {
			return errors.New("goat TLS client auth: no client certificate")
		}
		leaf := cs.PeerCertificates[0]
		if len(leaf.URIs) != 1 {
			return fmt.Errorf("goat TLS client auth: client certificate has %d URI SANs, not exactly one", len(leaf.URIs))
		}
		if id := leaf.URIs[0].String(); !ids[id] {
			return fmt.Errorf("goat TLS client auth: client SPIFFE ID %q is not allowed", id)
		}
		return nil
	}
}

// apply makes srv's TLS listener require a client certificate. It runs after
// graceful.WithDefaults has set the server's TLS defaults, once for each server.
func (a *goatClientAuth) apply(srv *http.Server) {
	if srv.TLSConfig == nil {
		srv.TLSConfig = &tls.Config{}
	}
	c := srv.TLSConfig
	c.ClientAuth = tls.RequireAndVerifyClientCert
	a.mu.Lock()
	c.ClientCAs = a.pool // currentPool may be replacing it for a server already serving
	a.mu.Unlock()
	c.VerifyConnection = a.verifier(a.ids)
	l := &goatListener{a: a, base: c}
	c.GetConfigForClient = l.configFor
}
