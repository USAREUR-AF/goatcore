package handlers

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/audit"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/config"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/kratos"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
)

func TestRecoverySessionsToEnd(t *testing.T) {
	t0 := time.Date(2026, 12, 10, 12, 0, 0, 0, time.UTC)
	code := func(id string, at time.Time) kratos.Session {
		return kratos.Session{ID: id, Active: true, AuthenticationMethods: []kratos.AuthenticationMethod{{Method: "code_recovery", CompletedAt: at}}}
	}
	other := kratos.Session{ID: "pw", Active: true, AuthenticationMethods: []kratos.AuthenticationMethod{{Method: "webauthn", CompletedAt: t0}}}
	for _, tc := range []struct {
		name  string
		added []time.Time
		now   time.Time
		want  string
	}{
		{"a passkey added after the code", []time.Time{t0.Add(5 * time.Minute)}, t0.Add(6 * time.Minute), "s1:passkey_added"},
		{"no passkey, within the hour", nil, t0.Add(59 * time.Minute), ""},
		{"no passkey, the hour passed", nil, t0.Add(time.Hour), "s1:hour_passed"},
		{"only a passkey older than the code, within the hour", []time.Time{t0.Add(-time.Hour)}, t0.Add(10 * time.Minute), ""},
		{"only a passkey older than the code, the hour passed", []time.Time{t0.Add(-time.Hour)}, t0.Add(61 * time.Minute), "s1:hour_passed"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var got []string
			for _, e := range recoverySessionsToEnd([]kratos.Session{code("s1", t0), other}, tc.added, tc.now) {
				got = append(got, e.SessionID+":"+e.Why)
			}
			if strings.Join(got, ",") != tc.want {
				t.Fatalf("got %v, want %q", got, tc.want)
			}
		})
	}
}

// The hook refuses without the token, takes only the id from the body, and
// ends only the code's session once a passkey was added after it.
func TestPasskeyRegisteredHook(t *testing.T) {
	codeAt := time.Now().Add(-10 * time.Minute).UTC().Format(time.RFC3339)
	addedAt := time.Now().Add(-1 * time.Minute).UTC().Format(time.RFC3339)
	var mu sync.Mutex
	var deleted []string
	kr := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case r.Method == http.MethodGet && r.URL.Path == "/admin/identities/id-1":
			_, _ = w.Write([]byte(`{"id":"id-1","traits":{"email":"u@example.org"},"credentials":{"webauthn":{"config":{"credentials":[{"is_passwordless":true,"added_at":"` + addedAt + `"}]}}}}`))
		case r.Method == http.MethodGet && r.URL.Path == "/admin/identities/id-1/sessions":
			_, _ = w.Write([]byte(`[{"id":"code-s","active":true,"authentication_methods":[{"method":"code_recovery","completed_at":"` + codeAt + `"}]},
				{"id":"other-s","active":true,"authentication_methods":[{"method":"webauthn","completed_at":"` + addedAt + `"}]}]`))
		case r.Method == http.MethodDelete && strings.HasPrefix(r.URL.Path, "/admin/sessions/"):
			mu.Lock()
			deleted = append(deleted, strings.TrimPrefix(r.URL.Path, "/admin/sessions/"))
			mu.Unlock()
			w.WriteHeader(http.StatusNoContent)
		default:
			http.NotFound(w, r)
		}
	}))
	defer kr.Close()
	s := &Server{Cfg: &config.Config{RecoveryHookToken: "hook-token"}, Kratos: map[string]*kratos.Client{"tenant": kratos.NewClient(kr.URL)}, Audit: audit.NewStderrEmitter(16)}
	post := func(auth, body string) int {
		req := httptest.NewRequestWithContext(context.Background(), http.MethodPost, "/internal/recovery/passkey-registered", strings.NewReader(body))
		if auth != "" {
			req.Header.Set("Authorization", auth)
		}
		rec := httptest.NewRecorder()
		s.handlePasskeyRegistered(rec, req)
		return rec.Code
	}
	if c := post("", `{"identity_id":"id-1"}`); c != http.StatusUnauthorized {
		t.Fatalf("no token: %d", c)
	}
	if c := post("Bearer wrong", `{"identity_id":"id-1"}`); c != http.StatusUnauthorized {
		t.Fatalf("wrong token: %d", c)
	}
	if c := post("Bearer hook-token", `{}`); c != http.StatusBadRequest {
		t.Fatalf("no id: %d", c)
	}
	if len(deleted) != 0 {
		t.Fatalf("ended before an accepted call: %v", deleted)
	}
	if c := post("Bearer hook-token", `{"identity_id":"id-1"}`); c != http.StatusNoContent {
		t.Fatalf("accepted call: %d", c)
	}
	if strings.Join(deleted, ",") != "code-s" {
		t.Fatalf("ended %v, want only code-s", deleted)
	}
	s.Cfg.RecoveryHookToken = ""
	if c := post("Bearer hook-token", `{"identity_id":"id-1"}`); c != http.StatusServiceUnavailable {
		t.Fatalf("unconfigured: %d", c)
	}
}

// With no store to read the mints from, the sweep refuses rather than
// reporting nothing ended.
func TestSweepRecoverySessionsNeedsTheStore(t *testing.T) {
	s := &Server{Cfg: &config.Config{}}
	if _, err := s.SweepRecoverySessions(context.Background()); !errors.Is(err, errNoMintRecord) {
		t.Fatalf("got %v", err)
	}
}

// The sweep ends a code session an hour old for an identity with a recent
// mint, and nothing for one without.
func TestSweepRecoverySessions(t *testing.T) {
	codeAt := time.Now().Add(-61 * time.Minute).UTC().Format(time.RFC3339)
	var mu sync.Mutex
	var deleted []string
	kr := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case r.Method == http.MethodGet && strings.HasPrefix(r.URL.Path, "/admin/identities/") && strings.HasSuffix(r.URL.Path, "/sessions"):
			id := strings.TrimSuffix(strings.TrimPrefix(r.URL.Path, "/admin/identities/"), "/sessions")
			w.Header().Set("Content-Type", "application/json")
			_ = json.NewEncoder(w).Encode([]map[string]any{{"id": id + "-code", "active": true,
				"authentication_methods": []map[string]any{{"method": "code_recovery", "completed_at": codeAt}}}})
		case r.Method == http.MethodGet && strings.HasPrefix(r.URL.Path, "/admin/identities/"):
			_, _ = w.Write([]byte(`{"id":"x","traits":{"email":"u@example.org"}}`))
		case r.Method == http.MethodDelete && strings.HasPrefix(r.URL.Path, "/admin/sessions/"):
			mu.Lock()
			deleted = append(deleted, strings.TrimPrefix(r.URL.Path, "/admin/sessions/"))
			mu.Unlock()
			w.WriteHeader(http.StatusNoContent)
		default:
			http.NotFound(w, r)
		}
	}))
	defer kr.Close()
	s := newOnboardTestServer(t)
	s.Kratos = map[string]*kratos.Client{"tenant": kratos.NewClient(kr.URL)}
	now := time.Now()
	if _, err := s.Onboard.RecordRecoveryMint(context.Background(), onboardstore.RecoveryMint{Subject: "recent", Minter: "m", MintedAt: now.Add(-70 * time.Minute).Unix(), ExpiresAt: now.Add(23 * time.Hour).Unix(), Reason: "r"}); err != nil {
		t.Fatal(err)
	}
	if _, err := s.Onboard.RecordRecoveryMint(context.Background(), onboardstore.RecoveryMint{Subject: "long-ago", Minter: "m", MintedAt: now.Add(-72 * time.Hour).Unix(), ExpiresAt: now.Add(-48 * time.Hour).Unix(), Reason: "r"}); err != nil {
		t.Fatal(err)
	}
	n, err := s.SweepRecoverySessions(context.Background())
	if err != nil || n != 1 || strings.Join(deleted, ",") != "recent-code" {
		t.Fatalf("ended %d (%v), deleted %v", n, err, deleted)
	}
}

// A code used in the last minute of its lifespan, and a console that was down
// when that session's hour passed: the first sweep after the outage ends it.
func TestSweepRecoverySessionsAfterAnOutageAtTheEndOfTheLifespan(t *testing.T) {
	s := newOnboardTestServer(t)
	now := time.Now()
	usedAt := now.Add(-4 * time.Hour) // its hour passed three hours ago
	mintedAt := usedAt.Add(-s.recoveryLifespan() + 30*time.Second)
	var mu sync.Mutex
	var deleted []string
	kr := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case r.Method == http.MethodGet && r.URL.Path == "/admin/identities/late/sessions":
			_ = json.NewEncoder(w).Encode([]map[string]any{{"id": "late-code", "active": true,
				"authentication_methods": []map[string]any{{"method": "code_recovery", "completed_at": usedAt.UTC().Format(time.RFC3339)}}}})
		case r.Method == http.MethodGet && r.URL.Path == "/admin/identities/late":
			_, _ = w.Write([]byte(`{"id":"late","traits":{"email":"u@example.org"}}`))
		case r.Method == http.MethodDelete && strings.HasPrefix(r.URL.Path, "/admin/sessions/"):
			mu.Lock()
			deleted = append(deleted, strings.TrimPrefix(r.URL.Path, "/admin/sessions/"))
			mu.Unlock()
			w.WriteHeader(http.StatusNoContent)
		default:
			http.NotFound(w, r)
		}
	}))
	defer kr.Close()
	s.Kratos = map[string]*kratos.Client{"tenant": kratos.NewClient(kr.URL)}
	if _, err := s.Onboard.RecordRecoveryMint(context.Background(), onboardstore.RecoveryMint{Subject: "late", Minter: "m", MintedAt: mintedAt.Unix(), ExpiresAt: mintedAt.Add(s.recoveryLifespan()).Unix(), Reason: "r"}); err != nil {
		t.Fatal(err)
	}
	n, err := s.SweepRecoverySessions(context.Background())
	if err != nil || n != 1 || strings.Join(deleted, ",") != "late-code" {
		t.Fatalf("ended %d (%v), deleted %v", n, err, deleted)
	}
}

// The sweep's window is only right while kratosSessionLifespan is what the ory
// role renders.
func TestKratosSessionLifespanMatchesTheRole(t *testing.T) {
	b, err := os.ReadFile(filepath.Join("..", "..", "..", "ansible", "roles", "ory", "templates", "ory", "kratos.yaml.j2"))
	if err != nil {
		t.Fatal(err)
	}
	want := "\nsession:\n  lifespan: " + strconv.Itoa(int(kratosSessionLifespan.Hours())) + "h\n"
	if !strings.Contains(string(b), want) {
		t.Fatalf("kratos.yaml.j2 does not render session.lifespan as %s", kratosSessionLifespan)
	}
}

// With no tenant Kratos the sweep warns once and does not start, rather than
// warning on every pass.
func TestRunRecoverySweepWarnsOnceWithoutTenant(t *testing.T) {
	var buf bytes.Buffer
	saved := slog.Default()
	slog.SetDefault(slog.New(slog.NewTextHandler(&buf, nil)))
	t.Cleanup(func() { slog.SetDefault(saved) })

	s := newOnboardTestServer(t)
	s.Kratos = map[string]*kratos.Client{}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	done := make(chan struct{})
	go func() { s.RunRecoverySweep(ctx, time.Millisecond); close(done) }()
	select {
	case <-done:
	case <-ctx.Done():
		t.Fatal("the sweep kept running with no tenant identity provider")
	}
	if got := strings.Count(buf.String(), "level=WARN"); got != 1 || !strings.Contains(buf.String(), "no tenant identity provider") {
		t.Fatalf("want one warning naming the missing provider, got %d:\n%s", got, buf.String())
	}
}
