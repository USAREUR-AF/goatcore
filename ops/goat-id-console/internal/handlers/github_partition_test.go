package handlers

import (
	"encoding/json"
	"io"
	"net/http"
	"os"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/audit"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/config"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/securityadvance"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/siteid"
)

// Invoked by the two-site Spock harness. The databases are real and the
// GitHub transports are local fixtures, so no deployed credentials are used.
func TestGitHubLifecyclePartition(t *testing.T) {
	phase := os.Getenv("TEST_GITHUB_PARTITION_PHASE")
	if phase == "" {
		t.Skip("run through the Spock partition harness")
	}
	ctx := t.Context()
	site := siteid.Identity{Site: os.Getenv("TEST_GITHUB_PARTITION_SITE"), Hub: "site_a"}
	store, err := onboardstore.Open(os.Getenv("TEST_GITHUB_PARTITION_DSN"), onboardstore.WithSite(site))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = store.Close() })
	cfg := &config.Config{
		Site: site, SecurityAdvanceRepo: "example-org/advance-notices", SecurityAdvanceToken: "fixture-grant",
		GitHubOffboardOrg: "example-org", GitHubOffboardToken: "fixture-cleanup",
	}
	s, err := NewServer(cfg, nil, nil, nil, audit.NewStderrEmitter(10), nil, store)
	if err != nil {
		t.Fatal(err)
	}
	var calls, grants atomic.Int64
	if (s.SecurityAdvance != nil) != site.IsHub() {
		t.Fatalf("wrong invitation authority for site %s", site.Site)
	}
	if s.SecurityAdvance != nil {
		s.SecurityAdvance = advanceClient(t, &calls, &grants, false)
	}
	cancellations, removals := 0, 0
	s.GitHubOffboard = securityadvance.NewOffboarder(cfg.GitHubOffboardOrg, cfg.GitHubOffboardToken, advanceTransport(func(r *http.Request) (*http.Response, error) {
		status, body := http.StatusOK, "[]"
		switch r.Method + " " + r.URL.Path {
		case "GET /user/43", "GET /users/departed-person":
			body = `{"id":43,"login":"departed-person","type":"User"}`
		case "GET /orgs/example-org":
			body = `{"login":"example-org","owned_private_repos":1}`
		case "GET /orgs/example-org/repos":
			body = `[{"id":1,"full_name":"example-org/advance-notices","visibility":"private"}]`
		case "GET /repos/example-org/advance-notices/invitations":
			if cancellations == 0 {
				body = `[{"id":99,"invitee":{"id":43,"login":"departed-person"}}]`
			}
		case "GET /repos/example-org/advance-notices/collaborators":
			if removals == 0 {
				body = `[{"id":43,"login":"departed-person"}]`
			}
		case "DELETE /repos/example-org/advance-notices/invitations/99":
			cancellations++
			status = http.StatusNoContent
		case "DELETE /repos/example-org/advance-notices/collaborators/departed-person":
			removals++
			status = http.StatusNoContent
		default:
			t.Fatalf("unexpected GitHub cleanup request: %s %s", r.Method, r.URL.Path)
		}
		return &http.Response{StatusCode: status, Body: io.NopCloser(strings.NewReader(body)), Header: make(http.Header)}, nil
	}))
	id := os.Getenv("TEST_GITHUB_PARTITION_ID")
	departure := os.Getenv("TEST_GITHUB_PARTITION_DEPARTURE")
	switch phase {
	case "grant":
		p := mustGetProposal(t, s, id)
		intent, err := json.Marshal(securityAdvanceRecord{
			Source: securityAdvanceSource, Repository: cfg.SecurityAdvanceRepo, GitHubID: 42, Login: "example-person",
			Permission: "pull", Actor: "admin@example.org", State: "queued",
		})
		if err != nil {
			t.Fatal(err)
		}
		if err := store.QueueSecurityAdvance(ctx, p, string(intent), cfg.GitHubOffboardOrg); err != nil {
			t.Fatal(err)
		}
		if sent, err := s.processSecurityAdvance(ctx, id); err != nil || !sent || grants.Load() != 1 {
			t.Fatalf("hub grant: sent=%v writes=%d error=%v", sent, grants.Load(), err)
		}
	case "queue-cleanup":
		if ok, err := store.MarkOffboardedFrom(ctx, departure, "admin@example.org", "access cut", cfg.GitHubOffboardOrg); err != nil || !ok {
			t.Fatalf("spoke departure: %v, %v", ok, err)
		}
		p := mustGetProposal(t, s, departure)
		if err := store.RetryGitHubOffboard(ctx, p, cfg.GitHubOffboardOrg, 43, false); err != nil {
			t.Fatal(err)
		}
	case "cleanup":
		p, err := s.processGitHubOffboard(ctx)
		if err != nil || p == nil || p.ID != departure || p.OffboardGitHubStatus != onboardstore.GitHubOffboardVerified ||
			cancellations != 1 || removals != 1 {
			t.Fatalf("hub cleanup: proposal=%+v cancellations=%d removals=%d error=%v", p, cancellations, removals, err)
		}
	case "check":
	default:
		t.Fatalf("unexpected harness phase %q", phase)
	}

	beforeGrants, beforeCancellations, beforeRemovals := grants.Load(), cancellations, removals
	if sent, err := s.processSecurityAdvance(ctx, id); err != nil || sent || grants.Load() != beforeGrants {
		t.Fatalf("unexpected invitation write at %s: sent=%v error=%v", site.Site, sent, err)
	}
	if p, err := s.processGitHubOffboard(ctx); err != nil || p != nil || cancellations != beforeCancellations || removals != beforeRemovals {
		t.Fatalf("unexpected cleanup write at %s: proposal=%+v error=%v", site.Site, p, err)
	}
}
