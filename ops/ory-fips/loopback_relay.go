// hydra-admin-loopback: a relay from a loopback address on the host to a TLS
// listener that requires a client certificate (row 7 of
// docs/design/validated-encryption-every-hop.md). Host tools that speak plain
// HTTP to 127.0.0.1 keep doing so; the relay carries each connection to the
// listener over mutual TLS with its own X.509-SVID.
//
// Built in the Dockerfile's admin-loopback stage with upstream_mtls.go in the
// same package, which reads the SVID, key and bundle and checks the server:
//
//	GOAT_LOOPBACK_LISTEN          loopback address to listen on, for example 127.0.0.1:4445
//	GOAT_LOOPBACK_UPSTREAM        host:port of the TLS listener, for example 127.0.0.1:14445
//	GOAT_TLS_UPSTREAM_CERT_FILE   the relay's X.509-SVID, PEM
//	GOAT_TLS_UPSTREAM_KEY_FILE    its private key, PEM
//	GOAT_TLS_UPSTREAM_CA_FILE     PEM bundle the server's chain must end at
//	GOAT_TLS_UPSTREAM_SPIFFE_IDS  <upstream>=<the server's SPIFFE ID>, exactly one entry
//
// Each accepted connection gets its own TLS connection to the upstream: TLS
// 1.3, the SVID as client certificate, the server's chain checked against the
// bundle and its one URI SAN against the listed ID, ALPN http/1.1 only (the
// relay carries the client's bytes as they come, so the upstream must not
// switch to HTTP/2). A failed dial or handshake closes the client connection
// and is logged. The relay refuses to start when the listen address is not a
// loopback IP, when any setting is missing, or when the SPIFFE ID list is not
// exactly the upstream.

package main

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"os"
	"os/signal"
	"sync"
	"syscall"
	"time"
)

const (
	loopbackListenEnv   = "GOAT_LOOPBACK_LISTEN"
	loopbackUpstreamEnv = "GOAT_LOOPBACK_UPSTREAM"
	loopbackDialTimeout = 10 * time.Second
)

type loopbackRelay struct {
	upstream string
	id       string
	tls      *goatUpstream
	dial     func(ctx context.Context, network, addr string) (net.Conn, error)
}

func loopbackFromEnv(getenv func(string) string, u *goatUpstream) (string, *loopbackRelay, error) {
	listen, upstream := getenv(loopbackListenEnv), getenv(loopbackUpstreamEnv)
	if listen == "" || upstream == "" {
		return "", nil, fmt.Errorf("%s and %s are both required", loopbackListenEnv, loopbackUpstreamEnv)
	}
	host, _, err := net.SplitHostPort(listen)
	if err != nil {
		return "", nil, fmt.Errorf("%s: %v", loopbackListenEnv, err)
	}
	if ip := net.ParseIP(host); ip == nil || !ip.IsLoopback() {
		return "", nil, fmt.Errorf("%s: %q is not a loopback IP address", loopbackListenEnv, host)
	}
	if _, _, err := net.SplitHostPort(upstream); err != nil {
		return "", nil, fmt.Errorf("%s: %v", loopbackUpstreamEnv, err)
	}
	if u == nil {
		return "", nil, fmt.Errorf("%s, %s, %s and %s are required", goatUpstreamCertEnv, goatUpstreamKeyEnv, goatUpstreamCAEnv, goatUpstreamIDsEnv)
	}
	id, ok := u.ids[upstream]
	if !ok || len(u.ids) != 1 {
		return "", nil, fmt.Errorf("%s must list exactly %s=<SPIFFE ID>", goatUpstreamIDsEnv, upstream)
	}
	var d net.Dialer
	return listen, &loopbackRelay{upstream: upstream, id: id, tls: u, dial: d.DialContext}, nil
}

// connect opens the mutual-TLS connection to the upstream.
func (r *loopbackRelay) connect(ctx context.Context) (net.Conn, error) {
	ctx, cancel := context.WithTimeout(ctx, loopbackDialTimeout)
	defer cancel()
	host, _, _ := net.SplitHostPort(r.upstream)
	conn, err := r.dial(ctx, "tcp", r.upstream)
	if err != nil {
		return nil, err
	}
	cfg := r.tls.config(host, r.id)
	cfg.NextProtos = []string{"http/1.1"}
	tc := tls.Client(conn, cfg)
	if err := tc.HandshakeContext(ctx); err != nil {
		_ = conn.Close()
		return nil, err
	}
	return tc, nil
}

func (r *loopbackRelay) serve(ctx context.Context, ln net.Listener) error {
	var wg sync.WaitGroup
	defer wg.Wait()
	for {
		c, err := ln.Accept()
		if err != nil {
			if ctx.Err() != nil || errors.Is(err, net.ErrClosed) {
				return nil
			}
			return err
		}
		wg.Add(1)
		go func() {
			defer wg.Done()
			r.handle(ctx, c)
		}()
	}
}

func (r *loopbackRelay) handle(ctx context.Context, c net.Conn) {
	defer c.Close()
	up, err := r.connect(ctx)
	if err != nil {
		log.Printf("hydra-admin-loopback: %s: %v", r.upstream, err)
		return
	}
	defer up.Close()
	done := make(chan struct{}, 2)
	pipe := func(dst, src net.Conn) {
		_, _ = io.Copy(dst, src)
		if cw, ok := dst.(interface{ CloseWrite() error }); ok {
			_ = cw.CloseWrite()
		}
		done <- struct{}{}
	}
	go pipe(up, c)
	go pipe(c, up)
	<-done
	<-done
}

func main() {
	log.SetFlags(0)
	listen, r, err := loopbackFromEnv(os.Getenv, goatUpstreamConfig)
	if err != nil {
		fmt.Fprintf(os.Stderr, "hydra-admin-loopback: refusing to start: %v\n", err)
		os.Exit(2)
	}
	ln, err := net.Listen("tcp", listen)
	if err != nil {
		fmt.Fprintf(os.Stderr, "hydra-admin-loopback: %v\n", err)
		os.Exit(1)
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	go func() { <-ctx.Done(); _ = ln.Close() }()
	log.Printf("hydra-admin-loopback: %s -> %s (%s)", listen, r.upstream, r.id)
	if err := r.serve(ctx, ln); err != nil {
		fmt.Fprintf(os.Stderr, "hydra-admin-loopback: %v\n", err)
		os.Exit(1)
	}
}
