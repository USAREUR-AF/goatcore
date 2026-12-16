package handlers

import (
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
)

// A missing destination list should leave the peer and its current access
// visible while the administrator is choosing a move.
func TestUserDetailMoveGroup_DestinationGroupsUnavailable(t *testing.T) {
	for _, tc := range []struct {
		name        string
		status      int
		token       string
		watcherDown bool
		slowGroups  bool
	}{
		{name: "empty group list", status: http.StatusOK, token: "fixture-planner"},
		{name: "group lookup fails", status: http.StatusBadGateway, token: "fixture-planner"},
		{name: "group lookup times out", status: http.StatusOK, token: "fixture-planner", slowGroups: true},
		{name: "watcher unavailable", status: http.StatusOK, token: "fixture-planner", watcherDown: true},
		{name: "planner not configured"},
		{name: "planner shares watcher token", token: "fixture-watcher"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			const email = "move-target@example.test"
			const peerName = "peer-move-target-acme-zagros-20260604-laptop"
			s := newAccessTestServer(t, email, "Move Target", []string{"PLATFORM-ADMIN"})
			profile := t.TempDir()
			scope := filepath.Join(profile, "_scope.yaml")
			if err := os.WriteFile(scope, []byte("version: 1\nscope: zagros\nconverge: enforce\n"), 0600); err != nil {
				t.Fatal(err)
			}
			s.Cfg.MembershipAuthority, s.Cfg.MembershipScopePath = "scope", scope
			s.Cfg.MovePlannerBin, s.Cfg.MovePlannerProfile = filepath.Join(profile, "goat"), profile
			s.Cfg.MovePlannerToken = tc.token
			s.Cfg.DevBypassAuth = true // The fake NetBird endpoint listens on loopback HTTP.
			s.Cfg.HoldRecordsPath = filepath.Clean(holdRecordsFixturePath)
			s.Cfg.EnrollWatchToken = "fixture-watcher"
			if err := s.Onboard.CreateProposal(ctx, &onboardstore.Proposal{
				Sponsor:      "sponsor-1",
				Env:          "zagros",
				Handle:       "move-target",
				Email:        email,
				Status:       onboardstore.ProposalOnboarded,
				ManifestJSON: "{}",
				Tier:         "developer",
			}); err != nil {
				t.Fatalf("CreateProposal: %v", err)
			}

			var groupLookups atomic.Int32
			nb := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				w.Header().Set("Content-Type", "application/json")
				switch r.URL.Path {
				case "/api/peers":
					if tc.watcherDown && r.Header.Get("Authorization") == "Token fixture-watcher" {
						w.WriteHeader(http.StatusUnauthorized)
						return
					}
					_, _ = w.Write([]byte(`[{"id":"p-move","name":"` + peerName + `","groups":[{"id":"g-dev","name":"ZAGROS-DEVELOPER"},{"name":"ZAGROS-SHARED  ACCESS"}]}]`))
				case "/api/setup-keys":
					_, _ = w.Write([]byte(`[]`))
				case "/api/groups":
					groupLookups.Add(1)
					if r.Header.Get("Authorization") != "Token "+tc.token {
						t.Error("Move Group group lookup used the wrong credential")
					}
					if tc.status == 0 {
						w.WriteHeader(http.StatusForbidden)
						return
					}
					if tc.slowGroups {
						select {
						case <-r.Context().Done():
						case <-time.After(meshMovePageReadBudget + time.Second):
							t.Error("planner group lookup exceeded the page budget")
						}
						return
					}
					w.WriteHeader(tc.status)
					if tc.watcherDown {
						_, _ = w.Write([]byte(`[{"name":"ZAGROS-OBSERVER"},{"name":"zagros-observer"}]`))
					} else {
						_, _ = w.Write([]byte(`[]`))
					}
				default:
					http.NotFound(w, r)
				}
			}))
			t.Cleanup(nb.Close)
			s.Cfg.NotifyMgmtURL, s.Cfg.MovePlannerReadURL = nb.URL, nb.URL

			req := httptest.NewRequestWithContext(ctx, http.MethodGet, "/users/id-1?idp=tenant", nil)
			req.Header.Set("X-Forwarded-Email", "admin@example.test")
			req.Header.Set("X-Forwarded-Groups", "PLATFORM-ADMIN")
			rec := httptest.NewRecorder()
			s.Routes().ServeHTTP(rec, req)

			if rec.Code != http.StatusOK {
				t.Fatalf("status = %d, want 200; body: %s", rec.Code, rec.Body.String())
			}
			wantLookups := int32(1)
			wantCopy := []string{peerName, "ZAGROS-DEVELOPER", "No destination groups are available.", `data-move-preview disabled`, `value="ZAGROS-SHARED  ACCESS"`}
			if tc.watcherDown {
				wantCopy = []string{"Peer list unavailable", "Devices available to move", peerName,
					`data-move-preview-url`, `>ZAGROS-OBSERVER</li>`, `>zagros-observer</li>`}
			}
			if tc.status == 0 {
				wantLookups = 0
				wantCopy = []string{peerName, "Move preview is currently unavailable."}
			}
			if tc.slowGroups {
				wantCopy = []string{peerName, "ZAGROS-DEVELOPER", "Move preview is currently unavailable."}
				if strings.Contains(rec.Body.String(), "data-move-preview-url") {
					t.Error("timed-out planner exposes the preview URL")
				}
			}
			if got := groupLookups.Load(); got != wantLookups {
				t.Fatalf("group lookups = %d, want %d", got, wantLookups)
			}
			body := rec.Body.String()
			if tc.status == 0 && strings.Contains(body, "data-move-preview-url") {
				t.Error("disabled planner exposes the preview URL")
			}
			for _, want := range wantCopy {
				if !strings.Contains(body, want) {
					t.Errorf("user detail is missing %q", want)
				}
			}
			if strings.Contains(body, `aria-autocomplete="list"`) != tc.watcherDown {
				t.Error("destination selection does not match planner group availability")
			}
		})
	}
}
