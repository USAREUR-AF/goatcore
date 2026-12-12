package handlers

import (
	"context"
	"go/ast"
	"go/parser"
	"go/token"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/siteid"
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

// routePick is the pick routeWriteClasses holds for a route, so a probe
// checks the class the gate uses, not a function of the same name.
func routePick(t *testing.T, pattern string) func(*Server, *http.Request) ([]int, string) {
	t.Helper()
	rc, ok := routeWriteClasses[pattern]
	if !ok || rc.pick == nil {
		t.Fatalf("%q has no pick in routeWriteClasses", pattern)
	}
	return rc.pick
}

// mintingPickProbes call a route's pick with a request that mints and with
// one that does not, and check that only the first needs class 1.
var mintingPickProbes = map[string]func(t *testing.T){
	"POST /api/onboard/proposals/{id}/result": func(t *testing.T) {
		for status, wantNew := range map[string]bool{"onboarded": true, "failed": false, "offboarded": false} {
			r := httptest.NewRequest("POST", "/api/onboard/proposals/x/result", strings.NewReader(`{"status":"`+status+`"}`))
			cs, refusal := routePick(t, "POST /api/onboard/proposals/{id}/result")(nil, r)
			if refusal != "" || slices.Contains(cs, cNew) != wantNew {
				t.Errorf("proposal result %q: classes %v, refusal %q; want class 1: %v", status, cs, refusal, wantNew)
			}
		}
	},
	"POST /api/onboard/actions/{id}/claim": func(t *testing.T) {
		s := newOnboardTestServer(t)
		ctx := context.Background()
		p := &onboardstore.Proposal{Sponsor: "op", Env: "zagros", Handle: "claim-probe", Email: "claim-probe@example.org",
			ManifestJSON: ownedDeveloperManifest, Status: onboardstore.ProposalOnboarded, Complete: true}
		if err := s.Onboard.CreateProposal(ctx, p); err != nil {
			t.Fatal(err)
		}
		reissue, err := s.Onboard.EnqueueAction(ctx, p.ID, onboardstore.ActionReissueHandset, "op")
		if err != nil {
			t.Fatal(err)
		}
		hold, err := s.Onboard.EnqueueHoldAction(ctx, "zagros", "peer-1", time.Now().UTC(), "peer-one", "op", `{}`)
		if err != nil {
			t.Fatal(err)
		}
		for id, wantNew := range map[string]bool{reissue.ID: true, hold.ID: false} {
			r := httptest.NewRequest("POST", "/api/onboard/actions/"+id+"/claim", nil)
			r.SetPathValue("id", id)
			cs, refusal := routePick(t, "POST /api/onboard/actions/{id}/claim")(s, r)
			if refusal != "" || slices.Contains(cs, cNew) != wantNew {
				t.Errorf("claim of action %s: classes %v, refusal %q; want class 1: %v", id, cs, refusal, wantNew)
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
			cs, refusal := routePick(t, "POST /api/onboard/actions/{id}/result")(s, r)
			if refusal != "" || slices.Contains(cs, cNew) != wantNew {
				t.Errorf("key reissue result %q: classes %v, refusal %q; want class 1: %v", status, cs, refusal, wantNew)
			}
		}
	},
}

// runStartingRoutes queue or start a runner's run that ends in the welcome
// package's mint (C48): an approve, retry or restore puts a proposal on the
// runner's queue, a claim starts its run, and a key reissue queues and starts
// an action whose run re-sends the package. Each needs class 1, so away from
// the hub with class 1 closed nothing runs that could not record its mint.
// For the decision route the value lists the actions that start a run.
var runStartingRoutes = map[string][]string{
	"POST /api/onboard/proposals/{id}/approve":  nil,
	"POST /api/onboard/proposals/{id}/retry":    nil,
	"POST /api/onboard/proposals/{id}/restore":  nil,
	"POST /api/onboard/proposals/{id}/claim":    nil,
	"POST /onboarding/{id}/{action}":            {"approve", "retry"},
	"POST /onboarding/{id}/restore":             nil,
	"POST /onboarding/{id}/handset-key/reissue": nil,
	"POST /onboarding/{id}/device-key/reissue":  nil,
	"POST /api/onboard/actions/{id}/claim":      nil,
}

func TestEveryRouteThatStartsAMintingRunNeedsClassOne(t *testing.T) {
	for p, actions := range runStartingRoutes {
		rc, ok := routeWriteClasses[p]
		switch {
		case !ok:
			t.Errorf("%q starts a run that mints and has no entry in routeWriteClasses", p)
		case rc.pick != nil:
			if _, ok := mintingPickProbes[p]; !ok {
				t.Errorf("%q starts a run that mints and picks its class: add a probe to mintingPickProbes", p)
			}
		case len(actions) > 0:
			for _, a := range actions {
				if !slices.Contains(rc.byAction[a], cNew) {
					t.Errorf("%q action %q starts a run that mints (C48) and does not need class 1: %v", p, a, rc.byAction[a])
				}
			}
		default:
			if !slices.Contains(rc.classes, cNew) {
				t.Errorf("%q starts a run that mints (C48) and does not need class 1: classes %v", p, rc.classes)
			}
		}
	}
}

// Away from the hub with class 2 open and class 1 closed, an admin's approve
// is refused before the proposal reaches the runner's queue, and a runner's
// claim of a proposal already on the queue is refused before its run starts:
// the run would end in a mint this site cannot record. Both rows stay as they
// were. With class 1 open as well, the same claim starts the run.
func TestClassOneClosedRefusesTheApproveAndTheRunnerNeverStarts(t *testing.T) {
	ctx := context.Background()
	dsn := pgtest.DSN(t)
	away := siteid.Identity{Site: "site_b", Hub: "site_a"}
	b := siteServerWithClasses(t, dsn, away, siteid.OpenClasses(2))

	pending := &onboardstore.Proposal{Sponsor: "op", Env: "zagros", Handle: "awaiting", Email: "awaiting@example.org",
		ManifestJSON: ownedDeveloperManifest, Status: onboardstore.ProposalSponsorApproved, Complete: true}
	queued := &onboardstore.Proposal{Sponsor: "op", Env: "zagros", Handle: "queued", Email: "queued@example.org",
		ManifestJSON: ownedDeveloperManifest, Status: onboardstore.ProposalApproved, Complete: true}
	for _, p := range []*onboardstore.Proposal{pending, queued} {
		if err := b.Onboard.CreateProposal(ctx, p); err != nil {
			t.Fatal(err)
		}
	}
	pendingBefore, _ := b.Onboard.GetProposal(ctx, pending.ID)
	queuedBefore, _ := b.Onboard.GetProposal(ctx, queued.ID)

	res := postMachine(t, b.Routes(), "/api/onboard/proposals/"+pending.ID+"/approve", map[string]any{})
	if !closed(res.code, res.body) || !strings.Contains(res.body, "write class 1") || !strings.Contains(res.body, "C48") {
		t.Fatalf("approve with class 1 closed = %d %s; want 409 %s naming write class 1 and C48", res.code, res.body, codeWriteClassClosed)
	}
	sameRow(t, b, pendingBefore, "the refused approve")

	res = postMachine(t, b.Routes(), "/api/onboard/proposals/"+queued.ID+"/claim", nil)
	if !closed(res.code, res.body) {
		t.Fatalf("runner claim with class 1 closed = %d %s; want 409 %s", res.code, res.body, codeWriteClassClosed)
	}
	sameRow(t, b, queuedBefore, "the refused claim")

	open := siteServerWithClasses(t, dsn, away, siteid.OpenClasses(1, 2))
	res = postMachine(t, open.Routes(), "/api/onboard/proposals/"+queued.ID+"/claim", nil)
	if res.code != http.StatusOK {
		t.Fatalf("runner claim with classes 1 and 2 open = %d %s; want 200", res.code, res.body)
	}
	if got, _ := open.Onboard.GetProposal(ctx, queued.ID); got == nil || got.Status != onboardstore.ProposalOnboarding {
		t.Fatalf("the accepted claim left the proposal %+v, want %s", got, onboardstore.ProposalOnboarding)
	}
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
	// The functions that reach the mint are the mint and everything that
	// calls one of them: a walk back along caller edges, so a cycle in the
	// call graph cannot hide a caller.
	callers := map[string][]string{}
	for name, cs := range calls {
		for _, c := range cs {
			callers[c] = append(callers[c], name)
		}
	}
	minting := map[string]bool{mintRecord: true}
	queue := []string{mintRecord}
	for len(queue) > 0 {
		n := queue[0]
		queue = queue[1:]
		for _, c := range callers[n] {
			if !minting[c] {
				minting[c] = true
				queue = append(queue, c)
			}
		}
	}
	reaches := func(name string) bool { return minting[name] }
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
