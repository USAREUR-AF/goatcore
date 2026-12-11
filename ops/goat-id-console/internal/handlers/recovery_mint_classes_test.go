package handlers

import (
	"context"
	"go/ast"
	"go/parser"
	"go/token"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strconv"
	"strings"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
)

// mintRecord is the function every recovery-code mint goes through; it writes
// the recovery_code_mints row (inventory row C48, class 1).
const mintRecord = "mintRecoveryRecorded"

// mintingRoutesKnown are the routes that mint a recovery code today. The
// call-graph walk below must find each, so a walk that finds nothing fails
// rather than passing.
var mintingRoutesKnown = []string{
	"POST /users/new",
	"POST /users/{id}/recovery-link",
	"POST /invites/{token}/accept",
	"GET /onboarding/{id}/welcome",
	"POST /onboarding/{id}/welcome/resend",
	"POST /api/onboard/proposals/{id}/result",
	"POST /api/onboard/actions/{id}/result",
}

// A route whose handler can reach mintRecoveryRecorded writes a
// recovery_code_mints row, so away from the hub it needs class 1 (C48). The
// test walks this package's call graph from each route Routes registers; a
// minting route that is noWrite, or whose classes leave out class 1, fails.
// A route that picks its class from the request is checked by calling its
// pick with a request that mints (mintingPickProbes).
func TestEveryRouteThatMintsARecoveryCodeNeedsClassOne(t *testing.T) {
	routes, reaches := mintCallGraph(t)
	var minting []string
	for pattern, handlers := range routes {
		for _, h := range handlers {
			if reaches(h) {
				minting = append(minting, pattern)
				break
			}
		}
	}
	sort.Strings(minting)
	for _, want := range mintingRoutesKnown {
		if !slices.Contains(minting, want) {
			t.Errorf("the call-graph walk did not find %q, which mints a recovery code", want)
		}
	}
	for _, p := range minting {
		rc, ok := routeWriteClasses[p]
		switch {
		case !ok:
			t.Errorf("%q mints a recovery code and has no entry in routeWriteClasses", p)
		case rc.none:
			t.Errorf("%q mints a recovery code, which writes recovery_code_mints (C48, class 1), but is noWrite(%q)", p, rc.row)
		case rc.hubOnly:
		case rc.pick != nil:
			if _, ok := mintingPickProbes[p]; !ok {
				t.Errorf("%q mints a recovery code and picks its class: add a probe to mintingPickProbes", p)
			}
		case rc.byAction != nil:
			for a, cs := range rc.byAction {
				if !slices.Contains(cs, cNew) {
					t.Errorf("%q action %q may mint a recovery code (C48) and does not need class 1", p, a)
				}
			}
		default:
			if !slices.Contains(rc.classes, cNew) {
				t.Errorf("%q mints a recovery code, which writes recovery_code_mints (C48), and does not need class 1: classes %v", p, rc.classes)
			}
		}
	}
}

// mintingPickProbes call a route's pick with a request that mints and with
// one that does not, and check that only the first needs class 1.
var mintingPickProbes = map[string]func(t *testing.T){
	"POST /api/onboard/proposals/{id}/result": func(t *testing.T) {
		for status, wantNew := range map[string]bool{"onboarded": true, "failed": false, "offboarded": false} {
			r := httptest.NewRequest("POST", "/api/onboard/proposals/x/result", strings.NewReader(`{"status":"`+status+`"}`))
			cs, refusal := proposalResultClass(nil, r)
			if refusal != "" || slices.Contains(cs, cNew) != wantNew {
				t.Errorf("proposal result %q: classes %v, refusal %q; want class 1: %v", status, cs, refusal, wantNew)
			}
		}
	},
	"POST /api/onboard/actions/{id}/result": func(t *testing.T) {
		s := newOnboardTestServer(t)
		ctx := context.Background()
		p := &onboardstore.Proposal{Sponsor: "op", Env: "zagros", Handle: "mint-probe", Email: "mint-probe@example.org",
			ManifestJSON: ownedDeveloperManifest, Status: onboardstore.ProposalOnboarded, Complete: true}
		if err := s.Onboard.CreateProposal(ctx, p); err != nil {
			t.Fatal(err)
		}
		reissue, err := s.Onboard.EnqueueAction(ctx, p.ID, onboardstore.ActionReissueHandset, "op")
		if err != nil {
			t.Fatal(err)
		}
		for status, wantNew := range map[string]bool{"done": true, "failed": false} {
			r := httptest.NewRequest("POST", "/api/onboard/actions/"+reissue.ID+"/result", strings.NewReader(`{"status":"`+status+`"}`))
			r.SetPathValue("id", reissue.ID)
			cs, refusal := actionResultClass(s, r)
			if refusal != "" || slices.Contains(cs, cNew) != wantNew {
				t.Errorf("key reissue result %q: classes %v, refusal %q; want class 1: %v", status, cs, refusal, wantNew)
			}
		}
	},
}

func TestMintingPickProbes(t *testing.T) {
	for p, probe := range mintingPickProbes {
		t.Run(p, probe)
	}
}

// mintCallGraph parses this package's non-test files. It returns each route
// pattern Routes registers with the package functions named in its handler
// expression, and a test of whether a function can reach mintRecord.
func mintCallGraph(t *testing.T) (map[string][]string, func(string) bool) {
	t.Helper()
	fset := token.NewFileSet()
	files, err := filepath.Glob("*.go")
	if err != nil {
		t.Fatal(err)
	}
	decls := map[string]*ast.FuncDecl{}
	for _, f := range files {
		if strings.HasSuffix(f, "_test.go") {
			continue
		}
		src, err := os.ReadFile(f)
		if err != nil {
			t.Fatal(err)
		}
		af, err := parser.ParseFile(fset, f, src, 0)
		if err != nil {
			t.Fatal(err)
		}
		for _, d := range af.Decls {
			if fd, ok := d.(*ast.FuncDecl); ok && fd.Body != nil {
				decls[fd.Name.Name] = fd
			}
		}
	}
	if decls[mintRecord] == nil || decls["Routes"] == nil {
		t.Fatalf("this package has no %s or no Routes; the walk has nothing to start from", mintRecord)
	}
	// names lists the package functions a node names, called or passed.
	names := func(n ast.Node) []string {
		var out []string
		ast.Inspect(n, func(n ast.Node) bool {
			var name string
			switch x := n.(type) {
			case *ast.SelectorExpr:
				name = x.Sel.Name
			case *ast.Ident:
				name = x.Name
			}
			if _, ok := decls[name]; ok {
				out = append(out, name)
			}
			return true
		})
		return out
	}
	calls := map[string][]string{}
	for name, fd := range decls {
		calls[name] = names(fd.Body)
	}
	memo := map[string]bool{}
	var reaches func(string) bool
	reaches = func(name string) bool {
		if name == mintRecord {
			return true
		}
		if v, seen := memo[name]; seen {
			return v
		}
		memo[name] = false
		for _, c := range calls[name] {
			if reaches(c) {
				memo[name] = true
				return true
			}
		}
		return false
	}
	routes := map[string][]string{}
	ast.Inspect(decls["Routes"].Body, func(n ast.Node) bool {
		call, ok := n.(*ast.CallExpr)
		if !ok || len(call.Args) < 2 {
			return true
		}
		sel, ok := call.Fun.(*ast.SelectorExpr)
		if !ok || (sel.Sel.Name != "HandleFunc" && sel.Sel.Name != "Handle") {
			return true
		}
		lit, ok := call.Args[0].(*ast.BasicLit)
		if !ok || lit.Kind != token.STRING {
			return true
		}
		pattern, err := strconv.Unquote(lit.Value)
		if err != nil {
			return true
		}
		for _, a := range call.Args[1:] {
			routes[pattern] = append(routes[pattern], names(a)...)
		}
		return true
	})
	if len(routes) == 0 {
		t.Fatal("found no route in Routes")
	}
	return routes, reaches
}
