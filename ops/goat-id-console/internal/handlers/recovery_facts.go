package handlers

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"strings"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/kratos"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/selfcheck"
)

// readRecoverySubjectFacts reads what classifyRecoverySubject decides from
// (docs/design/recovery-code-approval.md §2). Every read that fails is
// marked unread rather than returned as an error, because an unread fact
// makes the subject privileged: the caller always gets an answer, and it
// never lowers the rule.
func (s *Server) readRecoverySubjectFacts(ctx context.Context, cli *kratos.Client, identityID string) recoverySubjectFacts {
	var f recoverySubjectFacts
	if id, err := cli.GetIdentity(ctx, identityID); err == nil {
		f.Identity = id
	}
	if s.Onboard != nil {
		if mints, err := s.Onboard.RecoveryMintsFor(ctx, identityID); err == nil {
			f.PriorMints, f.MintsRead = len(mints), true
		}
	}
	email := ""
	if f.Identity != nil {
		email = f.Identity.Email()
	}
	if email == "" {
		return f
	}
	if s.Cfg != nil && s.Cfg.RebuildApproversSet && s.Onboard != nil {
		if keys, err := s.Onboard.ActiveOperatorKeys(ctx, ""); err == nil {
			f.HandleRead = true
			for _, a := range s.Cfg.RebuildApprovers {
				if selfcheck.Same(a.Email, email) {
					f.RebuildApprover = true
				}
			}
			f.OperatorKey = operatorKeyHeldBy(keys, email)
		}
	}
	if role, ok := s.netbirdUserRole(ctx, email); ok {
		f.NetBirdRole, f.NetBirdRead = role, true
	}
	return f
}

func operatorKeyHeldBy(keys []*onboardstore.OperatorKey, email string) bool {
	for _, k := range keys {
		if selfcheck.Same(k.Email, email) {
			return true
		}
	}
	return false
}

// netbirdUserRole is the role of the NetBird user whose email is email ("" when
// there is none), through the NetBird management API the console holds for
// enrolment watching. ok is false when the API is not configured or did not
// answer.
func (s *Server) netbirdUserRole(ctx context.Context, email string) (role string, ok bool) {
	if s.Cfg == nil || s.Cfg.NotifyMgmtURL == "" || s.Cfg.EnrollWatchToken == "" {
		return "", false
	}
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, strings.TrimSuffix(s.Cfg.NotifyMgmtURL, "/")+"/api/users", nil)
	if err != nil {
		return "", false
	}
	req.Header.Set("Authorization", "Token "+s.Cfg.EnrollWatchToken)
	req.Header.Set("Accept", "application/json")
	resp, err := s.netbirdHTTP().Do(req)
	if err != nil {
		return "", false
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK {
		return "", false
	}
	var users []struct {
		Email         string `json:"email"`
		Role          string `json:"role"`
		IsServiceUser bool   `json:"is_service_user"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 8<<20)).Decode(&users); err != nil {
		return "", false
	}
	for _, u := range users {
		if !u.IsServiceUser && selfcheck.Same(u.Email, email) {
			return u.Role, true
		}
	}
	return "", true
}

// netbirdHTTP is the client for the NetBird management API; tests replace it.
func (s *Server) netbirdHTTP() *http.Client {
	if s.NetBirdHTTP != nil {
		return s.NetBirdHTTP
	}
	return &http.Client{Timeout: 15 * time.Second}
}
