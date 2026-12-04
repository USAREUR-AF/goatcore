//go:build ignore

// The partition harness's way to run the portal's own code against a site's
// portal_registry database. It is not built in place (hence the build
// constraint): admin-stores.sh copies it, without that line, into a scratch copy
// of ops/goat-zenoh-portal as cmd/harness-schema and builds it there with that
// module's Go image.
//
//	harness-schema <dsn>                               the registry's own Open, which applies every
//	                                                   migration the portal applies at start
//	harness-schema render <dsn> <config> <storage dir> the portal's renderACL: the approved orgs read
//	                                                   from that registry, rendered into the router
//	                                                   config by acl.Render, with no router to signal
//	harness-schema call <dsn> <method> <path> [json]   one request to the portal's own HTTP routes
//	                                                   (api.Server.Routes) on that registry, as the
//	                                                   operator; prints "<status> <code>" ("-" when
//	                                                   the answer carries no error code) and, on a
//	                                                   second line, the error's message
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"io/fs"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/acl"
	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/api"
	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/config"
	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registry"
	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/web"
)

// operatorKey is the operator API key of the portal call serves, in this
// process only.
const operatorKey = "partition-harness-operator-key-not-secret"

// call serves one request through the portal's routes and prints its answer.
func call(dsn, method, path, body string) {
	reg, err := registry.Open(dsn)
	if err != nil {
		fail("%v", err)
	}
	defer func() { _ = reg.Close() }()
	static, err := fs.Sub(web.Static, "static")
	if err != nil {
		fail("static: %v", err)
	}
	srv := api.New(&config.Config{OperatorAPIKey: operatorKey}, reg, nil, nil, nil, nil, nil, static)
	req := httptest.NewRequest(method, path, strings.NewReader(body))
	req.Header.Set("Authorization", "Bearer "+operatorKey)
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	rec := httptest.NewRecorder()
	srv.Routes().ServeHTTP(rec, req)
	var answer struct {
		Error struct {
			Code    string `json:"code"`
			Message string `json:"message"`
		} `json:"error"`
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &answer)
	code := answer.Error.Code
	if code == "" {
		code = "-"
	}
	fmt.Printf("%d %s\n%s\n", rec.Code, code, answer.Error.Message)
	if rec.Code >= http.StatusInternalServerError {
		fmt.Fprintf(os.Stderr, "harness-schema: %s %s answered %d: %s\n", method, path, rec.Code, rec.Body.String())
	}
}

func fail(format string, a ...any) {
	fmt.Fprintf(os.Stderr, "harness-schema: "+format+"\n", a...)
	os.Exit(1)
}

func main() {
	switch {
	case len(os.Args) == 2:
		reg, err := registry.Open(os.Args[1])
		if err != nil {
			fail("%v", err)
		}
		if err := reg.Close(); err != nil {
			fail("close: %v", err)
		}
	case len(os.Args) == 5 && os.Args[1] == "render":
		reg, err := registry.Open(os.Args[2])
		if err != nil {
			fail("%v", err)
		}
		defer func() { _ = reg.Close() }()
		ctx := context.Background()
		prefixes, err := reg.ApprovedVendorPrefixes(ctx)
		if err != nil {
			fail("approved orgs: %v", err)
		}
		r := &acl.Renderer{ConfigPath: os.Args[3], StorageDirPrefix: os.Args[4], ReloadFake: true}
		if err := r.Render(ctx, prefixes); err != nil {
			fail("render: %v", err)
		}
	case (len(os.Args) == 5 || len(os.Args) == 6) && os.Args[1] == "call":
		body := ""
		if len(os.Args) == 6 {
			body = os.Args[5]
		}
		call(os.Args[2], os.Args[3], os.Args[4], body)
	default:
		fmt.Fprintln(os.Stderr, "usage: harness-schema <postgres dsn>\n       harness-schema render <postgres dsn> <config path> <storage dir>\n       harness-schema call <postgres dsn> <method> <path> [json body]")
		os.Exit(2)
	}
}
