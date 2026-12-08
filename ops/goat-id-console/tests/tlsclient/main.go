// tlsclient is the probe's TLS client for the console's SPIFFE mTLS
// listener. tests/fips-probe.sh builds it with GOFIPS140 and runs it with
// GODEBUG=fips140=only, so it is a client in FIPS mode.
//
// It connects, sends GET /healthz (a mutual listener reports a missing or
// refused client certificate on the first read in TLS 1.3, not in the
// handshake), verifies the server certificate against -ca and the server's
// SPIFFE ID against -server-id, and prints one line:
//
//	ok group=<group> cipher=<suite> status=<http status>
//	refused: <error>
//
// Usage: tlsclient -addr host:port -ca ca.pem -server-id spiffe://... \
//
//	[-cert c.pem -key k.pem] [-groups SecP256r1MLKEM768,P-256 | default]
package main

import (
	"bufio"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"flag"
	"fmt"
	"net/http"
	"os"
	"strings"
	"time"
)

var groupNames = map[string]tls.CurveID{
	"SecP256r1MLKEM768":  tls.SecP256r1MLKEM768,
	"X25519MLKEM768":     tls.X25519MLKEM768,
	"SecP384r1MLKEM1024": tls.SecP384r1MLKEM1024,
	"P-256":              tls.CurveP256,
	"P-384":              tls.CurveP384,
	"X25519":             tls.X25519,
}

func main() {
	addr := flag.String("addr", "", "host:port")
	caFile := flag.String("ca", "", "trust bundle PEM")
	serverID := flag.String("server-id", "", "expected server SPIFFE ID")
	certFile := flag.String("cert", "", "client certificate PEM (none: no client certificate)")
	keyFile := flag.String("key", "", "client key PEM")
	groups := flag.String("groups", "default", "comma-separated groups to offer, or default (Go's own list)")
	flag.Parse()

	if err := run(*addr, *caFile, *serverID, *certFile, *keyFile, *groups); err != nil {
		var u usageError
		if errors.As(err, &u) {
			fmt.Fprintln(os.Stderr, "tlsclient:", err)
			os.Exit(2)
		}
		fmt.Println("refused:", err)
		return
	}
}

type usageError struct{ error }

func run(addr, caFile, serverID, certFile, keyFile, groups string) error {
	caPEM, err := os.ReadFile(caFile)
	if err != nil {
		return usageError{err}
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(caPEM) {
		return usageError{fmt.Errorf("no certificate in %s", caFile)}
	}
	cfg := &tls.Config{
		MinVersion: tls.VersionTLS13,
		// A SPIFFE certificate names no host: the chain and the SPIFFE ID are
		// checked in VerifyConnection instead of the stdlib name check.
		InsecureSkipVerify: true, //nolint:gosec // replaced by VerifyConnection
		VerifyConnection: func(cs tls.ConnectionState) error {
			if len(cs.PeerCertificates) == 0 {
				return errors.New("server sent no certificate")
			}
			inter := x509.NewCertPool()
			for _, c := range cs.PeerCertificates[1:] {
				inter.AddCert(c)
			}
			leaf := cs.PeerCertificates[0]
			if _, err := leaf.Verify(x509.VerifyOptions{Roots: pool, Intermediates: inter, KeyUsages: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}); err != nil {
				return fmt.Errorf("server certificate: %w", err)
			}
			for _, u := range leaf.URIs {
				if u.String() == serverID {
					return nil
				}
			}
			return fmt.Errorf("server SPIFFE ID %v, want %s", leaf.URIs, serverID)
		},
	}
	if certFile != "" {
		cert, err := tls.LoadX509KeyPair(certFile, keyFile)
		if err != nil {
			return usageError{err}
		}
		cfg.Certificates = []tls.Certificate{cert}
	}
	if groups != "default" {
		for _, g := range strings.Split(groups, ",") {
			id, ok := groupNames[g]
			if !ok {
				return usageError{fmt.Errorf("unknown group %q", g)}
			}
			cfg.CurvePreferences = append(cfg.CurvePreferences, id)
		}
	}

	d := &tls.Dialer{Config: cfg}
	conn, err := d.Dial("tcp", addr)
	if err != nil {
		return err
	}
	defer conn.Close() //nolint:errcheck // probe process exits next
	if err := conn.SetDeadline(time.Now().Add(10 * time.Second)); err != nil {
		return err
	}
	tc := conn.(*tls.Conn)
	if _, err := fmt.Fprintf(tc, "GET /healthz HTTP/1.1\r\nHost: probe\r\nConnection: close\r\n\r\n"); err != nil {
		return err
	}
	resp, err := http.ReadResponse(bufio.NewReader(tc), nil)
	if err != nil {
		return err
	}
	defer resp.Body.Close() //nolint:errcheck // probe process exits next
	cs := tc.ConnectionState()
	fmt.Printf("ok group=%s cipher=%s status=%d\n", groupName(cs.CurveID), tls.CipherSuiteName(cs.CipherSuite), resp.StatusCode)
	return nil
}

func groupName(id tls.CurveID) string {
	for n, v := range groupNames {
		if v == id {
			return n
		}
	}
	return id.String()
}
