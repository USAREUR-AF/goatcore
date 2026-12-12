package spiffemtls

import (
	"context"
	"crypto/tls"
	"net"
	"testing"
)

// TestServerConfigAcceptsSecP256r1MLKEM768 is ADR 1305's group probe for the
// console's mTLS listener (decision 5, step 1): the real ServerConfig accepts
// SecP256r1MLKEM768 from a client that offers it the way onboard-runner does,
// and still accepts the groups it accepted before (X25519MLKEM768 from a Go
// client with no group list, and P-256 alone).
func TestServerConfigAcceptsSecP256r1MLKEM768(t *testing.T) {
	ca := newCA(t)
	const (
		runnerID  = "spiffe://zagros.example/onboard-runner"
		consoleID = "spiffe://zagros.example/goat-id-console"
	)
	srvCert, srvKey := ca.leaf(t, consoleID)
	cliCert, cliKey := ca.leaf(t, runnerID)
	p := writeFiles(t, t.TempDir(), map[string][]byte{
		"bundle.pem":   ca.pem,
		"srv-cert.pem": srvCert, "srv-key.pem": srvKey,
		"cli-cert.pem": cliCert, "cli-key.pem": cliKey,
	})
	srvTLS, err := ServerConfig(p["srv-cert.pem"], p["srv-key.pem"], p["bundle.pem"], []string{runnerID})
	if err != nil {
		t.Fatalf("ServerConfig: %v", err)
	}

	for _, tc := range []struct {
		name   string
		groups []tls.CurveID
		want   tls.CurveID
	}{
		{"client offering SecP256r1MLKEM768 then P-256 (onboard-runner)", []tls.CurveID{tls.SecP256r1MLKEM768, tls.CurveP256}, tls.SecP256r1MLKEM768},
		{"client with Go defaults", nil, tls.X25519MLKEM768},
		{"client offering only P-256", []tls.CurveID{tls.CurveP256}, tls.CurveP256},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cliTLS, err := ClientConfig(p["cli-cert.pem"], p["cli-key.pem"], p["bundle.pem"], []string{consoleID})
			if err != nil {
				t.Fatalf("ClientConfig: %v", err)
			}
			cliTLS.CurvePreferences = tc.groups
			cli, srv := handshakeStates(t, srvTLS, cliTLS)
			if cli.CurveID != tc.want || srv.CurveID != tc.want {
				t.Fatalf("negotiated group: client %v, server %v; want %v", cli.CurveID, srv.CurveID, tc.want)
			}
			t.Logf("negotiated group %v", cli.CurveID)
		})
	}
}

// handshakeStates runs one handshake over loopback TCP and returns both ends'
// state. TCP, not net.Pipe: the server's session tickets need a buffer the
// client does not have to read.
func handshakeStates(t *testing.T, srvCfg, cliCfg *tls.Config) (client, server tls.ConnectionState) {
	t.Helper()
	ctx := context.Background()
	var lc net.ListenConfig
	ln, err := lc.Listen(ctx, "tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = ln.Close() }()
	type result struct {
		state tls.ConnectionState
		err   error
	}
	done := make(chan result, 1)
	go func() {
		c, err := ln.Accept()
		if err != nil {
			done <- result{err: err}
			return
		}
		defer func() { _ = c.Close() }()
		srv := tls.Server(c, srvCfg)
		err = srv.HandshakeContext(ctx)
		done <- result{srv.ConnectionState(), err}
	}()
	d := tls.Dialer{Config: cliCfg}
	conn, err := d.DialContext(ctx, "tcp", ln.Addr().String())
	if err != nil {
		t.Fatalf("client handshake: %v", err)
	}
	cli := conn.(*tls.Conn)
	defer func() { _ = cli.Close() }()
	r := <-done
	if r.err != nil {
		t.Fatalf("server handshake: %v", r.err)
	}
	return cli.ConnectionState(), r.state
}
