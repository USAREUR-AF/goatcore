package handlers

import (
	"context"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"strings"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/kratos"
)

// Ending the sessions a recovery code opened (docs/design/recovery-code-approval.md
// §4b): the Kratos settings hook calls the console once a passkey is
// registered, and a sweeper ends what the hook did not.

// recoverySessionHour is how long a code's session may live without a passkey
// added after it (ADR 1319 decision 11).
const recoverySessionHour = time.Hour

// kratosSessionLifespan is session.lifespan in the ory role's kratos.yaml.j2,
// the same on every deployment. It is how long a session nobody ends lives.
const kratosSessionLifespan = 24 * time.Hour

// recoverySessionEnd is one session the rule ends, and why.
type recoverySessionEnd struct {
	SessionID string
	Why       string // "passkey_added" or "hour_passed"
}

// recoverySessionsToEnd applies §4b item 4 to an identity's sessions: a session
// whose code_recovery method completed at t ends when a passwordless
// credential was added after t, or when an hour has passed since t. A
// credential added before t never keeps the session open.
func recoverySessionsToEnd(sessions []kratos.Session, passwordlessAdded []time.Time, now time.Time) []recoverySessionEnd {
	var out []recoverySessionEnd
	for _, s := range sessions {
		if !s.Active {
			continue
		}
		var t time.Time
		for _, m := range s.AuthenticationMethods {
			if m.Method == "code_recovery" && (t.IsZero() || m.CompletedAt.Before(t)) {
				t = m.CompletedAt
			}
		}
		if t.IsZero() {
			continue
		}
		switch {
		case anyAfter(passwordlessAdded, t):
			out = append(out, recoverySessionEnd{SessionID: s.ID, Why: "passkey_added"})
		case !now.Before(t.Add(recoverySessionHour)):
			out = append(out, recoverySessionEnd{SessionID: s.ID, Why: "hour_passed"})
		}
	}
	return out
}

func anyAfter(ts []time.Time, t time.Time) bool {
	for _, x := range ts {
		if x.After(t) {
			return true
		}
	}
	return false
}

// passwordlessAddedAt is when each of the identity's passwordless WebAuthn
// keys was added.
func passwordlessAddedAt(id *kratos.Identity) []time.Time {
	if id == nil {
		return nil
	}
	return id.Credentials["webauthn"].PasswordlessAddedAt
}

// endRecoverySessions reads the identity and its sessions from Kratos and ends
// the ones the rule names, auditing each. It returns how many it ended.
func (s *Server) endRecoverySessions(r *http.Request, cli *kratos.Client, identityID, by string) (int, error) {
	id, err := cli.GetIdentity(r.Context(), identityID)
	if err != nil {
		return 0, err
	}
	sessions, err := cli.ListIdentitySessions(r.Context(), identityID)
	if err != nil {
		return 0, err
	}
	ended := 0
	for _, e := range recoverySessionsToEnd(sessions, passwordlessAddedAt(id), time.Now()) {
		err := cli.DisableSession(r.Context(), e.SessionID)
		result, msg := "ok", ""
		if err != nil {
			result, msg = "error", err.Error()
		} else {
			ended++
		}
		s.emitAuditWithInviteToken(r, Actor{Email: by}, "recovery_session_ended", identityID, "", nil,
			map[string]interface{}{"session": e.SessionID, "why": e.Why}, false, result, msg)
	}
	return ended, nil
}

// handlePasskeyRegistered is the Kratos settings after-webauthn hook. It takes
// only the identity id from the body; what it ends is decided from Kratos's
// own records. Token-gated: RECOVERY_HOOK_TOKEN, compared in constant time.
// Served on the console's listener until the two-member network (step 4b2 of
// docs/design/recovery-code-approval.md) is built.
func (s *Server) handlePasskeyRegistered(w http.ResponseWriter, r *http.Request) {
	token := ""
	if s.Cfg != nil {
		token = strings.TrimSpace(s.Cfg.RecoveryHookToken)
	}
	if token == "" {
		http.Error(w, "recovery hook not configured", http.StatusServiceUnavailable)
		return
	}
	got := strings.TrimSpace(strings.TrimPrefix(r.Header.Get("Authorization"), "Bearer "))
	if subtle.ConstantTimeCompare([]byte(got), []byte(token)) != 1 {
		http.Error(w, "unauthorized", http.StatusUnauthorized)
		return
	}
	var body struct {
		IdentityID string `json:"identity_id"`
	}
	if err := json.NewDecoder(io.LimitReader(r.Body, 4096)).Decode(&body); err != nil || strings.TrimSpace(body.IdentityID) == "" {
		http.Error(w, "body must be {\"identity_id\": \"...\"}", http.StatusBadRequest)
		return
	}
	cli := s.Kratos["tenant"]
	if cli == nil {
		http.Error(w, "no tenant identity provider", http.StatusServiceUnavailable)
		return
	}
	if _, err := s.endRecoverySessions(r, cli, body.IdentityID, "<kratos-settings-hook>"); err != nil {
		http.Error(w, "kratos: "+err.Error(), http.StatusBadGateway)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// SweepRecoverySessions is §4b item 3: for every identity with a code minted
// within the recovery lifespan plus an hour plus a session's lifespan, it ends
// the code sessions the rule names. A code used in its last minute opens a
// session due to end at mint + lifespan + an hour; the session lifespan on top
// keeps its identity in the sweep for as long as that session can live, so a
// console that was down when the hour passed still ends it.
// It keeps no state; the mint record and Kratos are its inputs.
// A failure for one identity is logged and the sweep goes on to the next.
func (s *Server) SweepRecoverySessions(ctx context.Context) (int, error) {
	if err := s.recoverySweepReady(); err != nil {
		return 0, err
	}
	cli := s.Kratos["tenant"]
	since := time.Now().Add(-(s.recoveryLifespan() + recoverySessionHour + kratosSessionLifespan)).Unix()
	subjects, err := s.Onboard.RecentRecoveryMintSubjects(ctx, since)
	if err != nil {
		return 0, err
	}
	// The audit trail keys events to a request; the sweep has none of its own.
	r := (&http.Request{Header: http.Header{}}).WithContext(ctx)
	total := 0
	for _, id := range subjects {
		n, err := s.endRecoverySessions(r, cli, id, "<recovery-session-sweeper>")
		if err != nil {
			slog.WarnContext(ctx, "recovery session sweep: identity skipped", slog.String("identity", id), slog.Any("error", err))
			continue
		}
		total += n
	}
	return total, nil
}

var errNoTenantKratos = errors.New("no tenant identity provider")

// recoverySweepReady says whether the sweep has what it reads. Both are fixed
// when the console starts, so a missing one is reported once, not every pass.
func (s *Server) recoverySweepReady() error {
	if s.Onboard == nil {
		return errNoMintRecord
	}
	if s.Kratos["tenant"] == nil {
		return errNoTenantKratos
	}
	return nil
}

// RunRecoverySweep runs SweepRecoverySessions every interval until ctx ends.
// When the sweep cannot run (no store, no tenant Kratos), it logs one warning
// and returns, since neither can appear while the console runs.
func (s *Server) RunRecoverySweep(ctx context.Context, every time.Duration) {
	if err := s.recoverySweepReady(); err != nil {
		slog.WarnContext(ctx, "recovery session sweep not started", slog.Any("error", err))
		return
	}
	slog.InfoContext(ctx, "recovery session sweep armed", slog.Duration("every", every))
	t := time.NewTicker(every)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			if n, err := s.SweepRecoverySessions(ctx); err != nil {
				slog.WarnContext(ctx, "recovery session sweep failed", slog.Any("error", err))
			} else if n > 0 {
				slog.InfoContext(ctx, "recovery session sweep pass", slog.Int("ended", n))
			}
		}
	}
}
