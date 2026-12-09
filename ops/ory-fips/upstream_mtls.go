// Copied into github.com/ory/x/httpx by ox-patch.sh, as goat_upstream_mtls.go,
// in the copy of ory/x that Kratos's build uses. ox-patch.sh also makes
// newDefaultTransport (httpx/ssrf.go) call goatUpstreamMTLS on every
// transport it builds: the four behind httpx.NewResilientClient, which Kratos
// uses for its outbound calls (its Hydra client among them).
//
// Client certificates on Kratos's outbound calls (row 7 of
// docs/design/validated-encryption-every-hop.md): four environment variables,
// the names the selfservice-ui preload (selfservice-ui/goat-upstream-mtls.js)
// reads, give them:
//
//	GOAT_TLS_UPSTREAM_CERT_FILE   the X.509-SVID, PEM (spiffe-helper's svid.pem)
//	GOAT_TLS_UPSTREAM_KEY_FILE    its private key, PEM (svid-key.pem)
//	GOAT_TLS_UPSTREAM_CA_FILE     PEM bundle the server's chain must end at (bundle.pem)
//	GOAT_TLS_UPSTREAM_SPIFFE_IDS  comma-separated host:port=SPIFFE ID, for example
//	                              hydra:4445=spiffe://example.org/hydra
//
// None set: nothing changes. All four set: a call to a listed host:port
// presents the SVID, offers TLS 1.3 only with the groups SecP256r1MLKEM768,
// P-256 and P-384, and accepts the server only if its chain ends at a CA in
// the bundle and its certificate carries exactly one URI SAN, the SPIFFE ID
// listed for it. A call to any other host is verified as before, against the
// transport's TLS configuration and the system roots. Some but not all set,
// a malformed entry, or a file that cannot be read: the program stops as it
// starts.
//
// The three files are read again at the next listed call after their
// modification time or size changes, so a rotated SVID or bundle needs no
// restart. A new set that cannot be read leaves the last good one in use and
// is reported once on standard error.
//
// The TCP connection is made by the transport's own DialContext, read at each
// call, so ory/x's SSRF control applies to listed hosts as to any other. A
// call through a proxy does not use DialTLSContext; it carries no client
// certificate, and a listener that requires one refuses it.

package httpx

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	goatUpstreamCertEnv = "GOAT_TLS_UPSTREAM_CERT_FILE"
	goatUpstreamKeyEnv  = "GOAT_TLS_UPSTREAM_KEY_FILE"
	goatUpstreamCAEnv   = "GOAT_TLS_UPSTREAM_CA_FILE"
	goatUpstreamIDsEnv  = "GOAT_TLS_UPSTREAM_SPIFFE_IDS"
)

type goatFileStamp struct {
	mod  time.Time
	size int64
}

type goatUpstream struct {
	certFile, keyFile, caFile string
	ids                       map[string]string // host:port -> SPIFFE ID

	mu       sync.Mutex
	cert     *tls.Certificate
	pool     *x509.CertPool
	stamps   [3]goatFileStamp
	reported string
}

// goatUpstreamConfig is read before the package's init functions run, so
// the transports they build see it.
var goatUpstreamConfig = goatUpstreamMustFromEnv()

func goatUpstreamMustFromEnv() *goatUpstream {
	u, err := goatUpstreamFromEnv(os.Getenv)
	if err != nil {
		fmt.Fprintf(os.Stderr, "goat TLS upstream: refusing to start: %v\n", err)
		os.Exit(2)
	}
	return u
}

// goatUpstreamFromEnv returns nil and no error when no setting is given.
func goatUpstreamFromEnv(getenv func(string) string) (*goatUpstream, error) {
	names := []string{goatUpstreamCertEnv, goatUpstreamKeyEnv, goatUpstreamCAEnv, goatUpstreamIDsEnv}
	var set, unset []string
	for _, n := range names {
		if getenv(n) == "" {
			unset = append(unset, n)
		} else {
			set = append(set, n)
		}
	}
	if len(set) == 0 {
		return nil, nil
	}
	if len(unset) > 0 {
		return nil, fmt.Errorf("%s set without %s", strings.Join(set, ", "), strings.Join(unset, ", "))
	}
	u := &goatUpstream{
		certFile: getenv(goatUpstreamCertEnv),
		keyFile:  getenv(goatUpstreamKeyEnv),
		caFile:   getenv(goatUpstreamCAEnv),
		ids:      map[string]string{},
	}
	for _, e := range strings.Split(getenv(goatUpstreamIDsEnv), ",") {
		e = strings.TrimSpace(e)
		hostport, id, ok := strings.Cut(e, "=")
		if !ok {
			return nil, fmt.Errorf("%s: %q is not host:port=SPIFFE ID", goatUpstreamIDsEnv, e)
		}
		host, port, err := net.SplitHostPort(hostport)
		if n, perr := strconv.Atoi(port); err != nil || host == "" || perr != nil || n < 1 || n > 65535 || strconv.Itoa(n) != port {
			return nil, fmt.Errorf("%s: %q is not host:port", goatUpstreamIDsEnv, hostport)
		}
		if err := goatUpstreamCheckID(id); err != nil {
			return nil, fmt.Errorf("%s: %q: %v", goatUpstreamIDsEnv, id, err)
		}
		if _, dup := u.ids[hostport]; dup {
			return nil, fmt.Errorf("%s: %s is listed twice", goatUpstreamIDsEnv, hostport)
		}
		u.ids[hostport] = id
	}
	cert, pool, stamps, err := u.read()
	if err != nil {
		return nil, err
	}
	u.cert, u.pool, u.stamps = cert, pool, stamps
	return u, nil
}

// goatUpstreamCheckID accepts spiffe://<trust domain>/<path> with nothing else.
func goatUpstreamCheckID(s string) error {
	u, err := url.Parse(s)
	switch {
	case s == "":
		return errors.New("empty")
	case err != nil:
		return err
	case u.Scheme != "spiffe" || u.Host == "" || u.Port() != "" || u.User != nil:
		return errors.New("not spiffe://<trust domain>/<path>")
	case u.Path == "" || u.Path == "/" || strings.HasSuffix(u.Path, "/"):
		return errors.New("no workload path")
	case u.RawQuery != "" || u.Fragment != "" || strings.ContainsAny(s, "#?"):
		return errors.New("query or fragment")
	case u.String() != s:
		return errors.New("not in canonical form")
	}
	return nil
}

func goatStamp(path string) (goatFileStamp, error) {
	fi, err := os.Stat(path)
	if err != nil {
		return goatFileStamp{}, err
	}
	return goatFileStamp{fi.ModTime(), fi.Size()}, nil
}

// read loads the SVID, its key and the bundle, with the stamps taken before
// reading, so a change during the read is seen at the next call.
func (u *goatUpstream) read() (*tls.Certificate, *x509.CertPool, [3]goatFileStamp, error) {
	var stamps [3]goatFileStamp
	for i, p := range []string{u.certFile, u.keyFile, u.caFile} {
		s, err := goatStamp(p)
		if err != nil {
			return nil, nil, stamps, err
		}
		stamps[i] = s
	}
	cert, err := tls.LoadX509KeyPair(u.certFile, u.keyFile)
	if err != nil {
		return nil, nil, stamps, fmt.Errorf("%s, %s: %v", goatUpstreamCertEnv, goatUpstreamKeyEnv, err)
	}
	data, err := os.ReadFile(u.caFile)
	if err != nil {
		return nil, nil, stamps, err
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(data) {
		return nil, nil, stamps, fmt.Errorf("%s: no certificate in %s", goatUpstreamCAEnv, u.caFile)
	}
	return &cert, pool, stamps, nil
}

// current returns the SVID and bundle in use, read again when a file changed.
func (u *goatUpstream) current() (*tls.Certificate, *x509.CertPool) {
	u.mu.Lock()
	defer u.mu.Unlock()
	changed := false
	for i, p := range []string{u.certFile, u.keyFile, u.caFile} {
		if s, err := goatStamp(p); err != nil || !s.mod.Equal(u.stamps[i].mod) || s.size != u.stamps[i].size {
			changed = true
		}
	}
	if !changed {
		return u.cert, u.pool
	}
	cert, pool, stamps, err := u.read()
	if err != nil {
		if msg := err.Error(); msg != u.reported {
			fmt.Fprintf(os.Stderr, "goat TLS upstream: the SVID or bundle could not be read again, the previous ones stay in use: %v\n", err)
			u.reported = msg
		}
		return u.cert, u.pool
	}
	u.cert, u.pool, u.stamps, u.reported = cert, pool, stamps, ""
	fmt.Fprintf(os.Stderr, "goat TLS upstream: SVID and bundle read again\n")
	return u.cert, u.pool
}

// config is the client configuration for a listed host:port.
func (u *goatUpstream) config(host, id string) *tls.Config {
	cert, pool := u.current()
	return &tls.Config{
		ServerName:       host,
		MinVersion:       tls.VersionTLS13,
		CurvePreferences: []tls.CurveID{tls.SecP256r1MLKEM768, tls.CurveP256, tls.CurveP384},
		NextProtos:       []string{"h2", "http/1.1"},
		GetClientCertificate: func(*tls.CertificateRequestInfo) (*tls.Certificate, error) {
			return cert, nil
		},
		// The chain is checked against the bundle in VerifyConnection, with
		// the SPIFFE ID in place of a host name.
		InsecureSkipVerify: true,
		VerifyConnection: func(cs tls.ConnectionState) error {
			if len(cs.PeerCertificates) == 0 {
				return errors.New("goat TLS upstream: no server certificate")
			}
			leaf := cs.PeerCertificates[0]
			inter := x509.NewCertPool()
			for _, c := range cs.PeerCertificates[1:] {
				inter.AddCert(c)
			}
			if _, err := leaf.Verify(x509.VerifyOptions{Roots: pool, Intermediates: inter, KeyUsages: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}); err != nil {
				return fmt.Errorf("goat TLS upstream: %s: %v", host, err)
			}
			if len(leaf.URIs) != 1 || leaf.URIs[0].String() != id {
				return fmt.Errorf("goat TLS upstream: %s: server certificate URI SANs %v, want exactly %s", host, leaf.URIs, id)
			}
			return nil
		},
	}
}

// goatUpstreamMTLS gives t a DialTLSContext when the settings are given.
func goatUpstreamMTLS(t *http.Transport) {
	goatUpstreamMTLSWith(t, goatUpstreamConfig)
}

func goatUpstreamMTLSWith(t *http.Transport, u *goatUpstream) {
	if u == nil {
		return
	}
	t.DialTLSContext = func(ctx context.Context, network, addr string) (net.Conn, error) {
		host, _, err := net.SplitHostPort(addr)
		if err != nil {
			return nil, err
		}
		var cfg *tls.Config
		if id, ok := u.ids[addr]; ok {
			cfg = u.config(host, id)
		} else {
			if t.TLSClientConfig != nil {
				cfg = t.TLSClientConfig.Clone()
			} else {
				cfg = &tls.Config{}
			}
			if cfg.ServerName == "" {
				cfg.ServerName = host
			}
			if len(cfg.NextProtos) == 0 {
				cfg.NextProtos = []string{"h2", "http/1.1"}
			}
		}
		conn, err := t.DialContext(ctx, network, addr)
		if err != nil {
			return nil, err
		}
		if t.TLSHandshakeTimeout > 0 {
			var cancel context.CancelFunc
			ctx, cancel = context.WithTimeout(ctx, t.TLSHandshakeTimeout)
			defer cancel()
		}
		tc := tls.Client(conn, cfg)
		if err := tc.HandshakeContext(ctx); err != nil {
			_ = conn.Close()
			return nil, err
		}
		return tc, nil
	}
}
