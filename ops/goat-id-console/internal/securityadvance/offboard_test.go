package securityadvance

import (
	"errors"
	"fmt"
	"net/http"
	"slices"
	"strings"
	"testing"
)

func TestOffboardChecksEveryPrivateRepoAndVerifiesRemoval(t *testing.T) {
	for _, tc := range []struct {
		name       string
		orgStatus  int
		owned      int
		inherited  bool
		wantWrites int
		wantError  string
	}{
		{"complete", 200, 2, false, 2, ""},
		{"inherited access remains", 200, 2, true, 2, "access remains"},
		{"scoped token misses a repo", 200, 3, false, 0, "token sees 2 private repositories"},
		{"expired token", 401, 2, false, 0, "HTTP 401"},
		{"GitHub unavailable", 503, 2, false, 0, "HTTP 503"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			var writes []string
			handler := transportFunc(func(r *http.Request) (*http.Response, error) {
				if r.URL.Host != "api.github.com" || r.Header.Get("Authorization") != "Bearer cleanup-test-token" {
					t.Fatalf("unexpected GitHub request target or authentication: %s", r.URL)
				}
				path := r.URL.Path
				if r.Method == http.MethodDelete {
					if !slices.Contains([]string{"/repos/example-org/notice/invitations/99", "/repos/example-org/hand-granted/collaborators/renamed-person"}, path) {
						t.Fatalf("unexpected deletion %s", path)
					}
					writes = append(writes, path)
					return response(204, ""), nil
				}
				if r.Method != http.MethodGet {
					t.Fatalf("unexpected request %s %s", r.Method, path)
				}
				switch path {
				case "/user/42", "/users/renamed-person":
					return response(200, `{"id":42,"login":"renamed-person","type":"User"}`), nil
				case "/orgs/example-org":
					return response(tc.orgStatus, fmt.Sprintf(`{"login":"example-org","owned_private_repos":%d}`, tc.owned)), nil
				case "/orgs/example-org/repos":
					if r.URL.Query().Get("page") == "1" {
						page := response(200, `[{"id":1,"full_name":"example-org/notice","visibility":"private"},{"id":2,"full_name":"example-org/public","visibility":"public"}]`)
						page.Header.Set("Link", `<https://api.github.com/orgs/example-org/repos?page=2>; rel="next"`)
						return page, nil
					}
					return response(200, `[{"id":3,"full_name":"example-org/hand-granted","visibility":"private"}]`), nil
				case "/repos/example-org/notice/invitations":
					if !slices.Contains(writes, path+"/99") {
						return response(200, `[{"id":99,"invitee":{"id":42}},{"id":7,"invitee":{"id":43}}]`), nil
					}
				case "/repos/example-org/hand-granted/invitations", "/repos/example-org/notice/collaborators":
				case "/repos/example-org/hand-granted/collaborators":
					if r.URL.Query().Get("affiliation") == "direct" || tc.inherited {
						return response(200, `[{"id":42,"login":"renamed-person"},{"id":43,"login":"another-person"}]`), nil
					}
				default:
					t.Fatalf("unexpected request %s", r.URL)
				}
				return response(200, "[]"), nil
			})
			checked, err := NewOffboarder("example-org", "cleanup-test-token", handler).Remove(t.Context(), 42)
			if tc.wantError == "" {
				if err != nil || checked != 2 {
					t.Fatalf("checked=%d, error=%v", checked, err)
				}
			} else if err == nil || !strings.Contains(err.Error(), tc.wantError) {
				t.Fatalf("error=%v, want %q", err, tc.wantError)
			}
			if errors.Is(err, ErrRepositoryAccessRemains) != tc.inherited {
				t.Fatalf("unexpected remaining access status: %v", err)
			}
			if len(writes) != tc.wantWrites {
				t.Fatalf("writes=%v, want %d", writes, tc.wantWrites)
			}
		})
	}
}
