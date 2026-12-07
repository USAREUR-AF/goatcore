package handlers

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"slices"
	"strings"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/audit"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/securityadvance"
)

// Never use a mutable username from an intake manifest as authority to revoke
// another person's access. Use IDs an admin confirmed on this record.
func offboardGitHubIDs(p *onboardstore.Proposal) ([]int64, error) {
	var grants []securityAdvanceRecord
	if err := json.Unmarshal([]byte(p.RepoGrantsJSON), &grants); err != nil {
		return nil, errors.New("the GitHub grant history is unreadable")
	}
	// A crash can leave approval queued after GitHub has accepted the write.
	if p.SecurityAdvancePending != "" {
		var intent securityAdvanceRecord
		if err := json.Unmarshal([]byte(p.SecurityAdvancePending), &intent); err != nil {
			return nil, errors.New("the approved security-notice invitation is unreadable")
		}
		grants = append(grants, intent)
	}
	var ids []int64
	for _, grant := range grants {
		if grant.Source == securityAdvanceSource && grant.GitHubID > 0 {
			owner, _, hasRepo := strings.Cut(grant.Repository, "/")
			if p.OffboardGitHubOrg != "" && (!hasRepo || !strings.EqualFold(owner, p.OffboardGitHubOrg)) {
				return nil, errors.New("a recorded GitHub grant belongs to a different organization")
			}
			if !slices.Contains(ids, grant.GitHubID) {
				ids = append(ids, grant.GitHubID)
			}
		}
	}
	if p.OffboardGitHubID > 0 && !slices.Contains(ids, p.OffboardGitHubID) {
		ids = append(ids, p.OffboardGitHubID)
	}
	return ids, nil
}

func (s *Server) githubCleanupOrg() string {
	if s.GitHubOffboard == nil {
		return ""
	}
	return s.GitHubOffboard.Org()
}

func (s *Server) removeDepartedGitHub(ctx context.Context, p *onboardstore.Proposal, active []onboardstore.Proposal) (string, string) {
	if p.OffboardGitHubOrg == "" || !strings.EqualFold(p.OffboardGitHubOrg, s.githubCleanupOrg()) {
		return onboardstore.GitHubOffboardOpen, "The recorded cleanup organization does not match the console configuration."
	}
	ids, err := offboardGitHubIDs(p)
	if err != nil {
		return onboardstore.GitHubOffboardOpen, err.Error()
	}
	if len(ids) == 0 {
		return onboardstore.GitHubOffboardOpen, "No verified GitHub account is recorded. Verify the person's account before retrying."
	}
	for i := range active {
		boundIDs, err := offboardGitHubIDs(&active[i])
		if err != nil {
			return onboardstore.GitHubOffboardOpen, "Could not read the GitHub account binding for an active member."
		}
		if slices.ContainsFunc(boundIDs, func(id int64) bool { return slices.Contains(ids, id) }) {
			return onboardstore.GitHubOffboardOpen, "A GitHub account on this departure is also associated with an active member. Review the binding before removing access."
		}
	}
	return checkDepartedGitHub(ctx, ids, s.GitHubOffboard.Remove)
}

// Keep remote work below the worker's transaction lifetime.
func checkDepartedGitHub(ctx context.Context, ids []int64, check func(context.Context, int64) (int, error)) (string, string) {
	ctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
	defer cancel()
	repos := 0
	var problems []error
	for _, id := range ids {
		n, err := check(ctx, id)
		if err != nil {
			problems = append(problems, fmt.Errorf("account %d: %w", id, err))
		}
		repos += n
	}
	if err := errors.Join(problems...); err != nil {
		if errors.Is(err, securityadvance.ErrRepositoryAccessRemains) {
			return onboardstore.GitHubOffboardPresent, err.Error()
		}
		return onboardstore.GitHubOffboardOpen, err.Error()
	}
	return onboardstore.GitHubOffboardVerified, fmt.Sprintf("Verified %d private repository checks across %d GitHub account(s).", repos, len(ids))
}

// RunGitHubOffboard processes the GitHub step after the runner has reported
// its native cut. Failures require an admin retry, so a broken credential
// cannot create a hot retry loop. Pending work survives console restarts.
func (s *Server) RunGitHubOffboard(ctx context.Context) {
	tick := time.NewTicker(5 * time.Second)
	defer tick.Stop()
	for ctx.Err() == nil {
		attempt, cancel := context.WithTimeout(ctx, 3*time.Minute)
		p, err := s.processGitHubOffboard(attempt)
		cancel()
		switch {
		case err != nil && ctx.Err() == nil:
			slog.WarnContext(ctx, "could not record GitHub offboarding result", "err", err)
		case p != nil:
			ids, idsErr := offboardGitHubIDs(p)
			result := "ok"
			if idsErr != nil || p.OffboardGitHubStatus != onboardstore.GitHubOffboardVerified {
				result = "error"
			}
			s.Audit.Emit(ctx, audit.Event{
				Actor: audit.Actor{Email: "github-offboard-worker"}, Action: "offboard_github_result",
				Target: audit.Target{Email: p.Email},
				Result: result,
				After: map[string]any{
					"proposal_id": p.ID, "requested_by": p.OffboardRequestedBy,
					"github_ids": ids, "organization": s.GitHubOffboard.Org(), "status": p.OffboardGitHubStatus, "note": p.OffboardGitHubNote,
				},
			})
			continue
		}
		select {
		case <-ctx.Done():
			return
		case <-tick.C:
		}
	}
}

func (s *Server) processGitHubOffboard(ctx context.Context) (*onboardstore.Proposal, error) {
	if s.GitHubOffboard == nil || (!s.Cfg.Site.SingleSite() && !s.Cfg.Site.IsHub()) {
		return nil, nil
	}
	return s.Onboard.ProcessGitHubOffboard(ctx, s.removeDepartedGitHub)
}

func (s *Server) githubOffboardPerson(w http.ResponseWriter, r *http.Request) (*securityAdvanceView, bool) {
	w.Header().Set("Cache-Control", "no-store")
	if s.Onboard == nil || s.GitHubOffboard == nil {
		s.renderError(w, r, http.StatusServiceUnavailable, "Private repository cleanup is not configured.")
		return nil, false
	}
	p, err := s.Onboard.GetProposal(r.Context(), r.PathValue("id"))
	if errors.Is(err, onboardstore.ErrNotFound) {
		s.renderError(w, r, http.StatusNotFound, "Departure not found.")
		return nil, false
	}
	if err != nil {
		s.renderError(w, r, http.StatusServiceUnavailable, "Could not read the departure.")
		return nil, false
	}
	if !slices.Contains(onboardstore.DepartureStatuses, p.Status) {
		s.renderError(w, r, http.StatusConflict, "This person has no departure on record.")
		return nil, false
	}
	if s.personAboveTierVr6w(r, p) {
		s.renderError(w, r, http.StatusForbidden, tierCeilingRefusal)
		return nil, false
	}
	name, _ := manifestIdentity(p.ManifestJSON)
	ids, idsErr := offboardGitHubIDs(p)
	departed := p.Status == onboardstore.ProposalOffboarded || p.Status == onboardstore.ProposalOffboardFailed
	knownAccount := idsErr == nil && len(ids) != 0
	v := &securityAdvanceView{Proposal: p, Name: name, Repository: s.GitHubOffboard.Org(),
		KnownAccount: knownAccount,
		CanRetry:     departed && p.OffboardGitHubStatus != onboardstore.GitHubOffboardPending && p.OffboardGitHubStatus != onboardstore.GitHubOffboardVerified,
		CanRecheckRetry: departed && knownAccount && p.OffboardGitHubStatus == onboardstore.GitHubOffboardVerified &&
			p.OffboardGitHubOrg != "" && strings.EqualFold(p.OffboardGitHubOrg, s.GitHubOffboard.Org())}
	if p.OffboardGitHubOrg != "" && !strings.EqualFold(v.Repository, p.OffboardGitHubOrg) {
		v.Repository = p.OffboardGitHubOrg
		v.CanRetry = false
		v.Error = "Restore the recorded cleanup organization in the console configuration before retrying."
	}
	return v, true
}

func (s *Server) handleGitHubOffboard(w http.ResponseWriter, r *http.Request) {
	v, ok := s.githubOffboardPerson(w, r)
	if !ok {
		return
	}
	if login := r.URL.Query().Get("login"); login != "" && v.CanRetry {
		account, err := s.GitHubOffboard.Lookup(r.Context(), login)
		if err != nil {
			v.Error = err.Error()
		} else {
			v.Account = &account
			v.Confirmation = s.advanceConfirmation(v, auditActor(r).Email, account.Login, account.ID, time.Now().Add(10*time.Minute).Unix())
		}
	}
	s.render(w, r, "github-offboard", &pageVars{Title: "GitHub offboarding", SecurityAdvance: v})
}

func (s *Server) handleGitHubOffboardRetry(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, 8192)
	if err := s.validateCSRF(r); err != nil {
		s.renderError(w, r, http.StatusBadRequest, "Reload the departure and try again.")
		return
	}
	v, ok := s.githubOffboardPerson(w, r)
	if !ok {
		return
	}
	if !v.CanRetry && !v.CanRecheckRetry {
		s.renderError(w, r, http.StatusConflict, "Wait for the current departure or GitHub cleanup to finish.")
		return
	}
	actor := auditActor(r)
	var accountID int64
	if v.CanRecheckRetry && r.PostForm.Get("confirmation") != "" {
		s.renderError(w, r, http.StatusBadRequest, "Recheck the recorded GitHub account before retrying cleanup.")
		return
	}
	if r.PostForm.Get("confirmation") != "" {
		accountID = s.confirmedGitHubID(r, v, actor)
		if accountID == 0 {
			s.renderError(w, r, http.StatusBadRequest, "Preview the account and confirm that it belongs to this person.")
			return
		}
	} else if !v.KnownAccount {
		s.renderError(w, r, http.StatusBadRequest, "Verify a GitHub account before retrying cleanup.")
		return
	}
	verified := false
	if s.stepUpRequired("offboard_identity") {
		step := s.requireStepUp(w, r, actor, "offboard_identity")
		if step.Handled {
			return
		}
		verified = step.Verified
		actor.AAL = aalLabel(verified)
	}
	var recheckStatus string
	if v.CanRecheckRetry {
		ids, err := offboardGitHubIDs(v.Proposal)
		if err != nil {
			s.renderError(w, r, http.StatusConflict, "Could not read the recorded GitHub accounts.")
			return
		}
		ctx, cancel := context.WithTimeout(r.Context(), 15*time.Second)
		defer cancel()
		recheckStatus, _ = checkDepartedGitHub(ctx, ids, s.GitHubOffboard.Check)
		if recheckStatus == onboardstore.GitHubOffboardVerified {
			s.renderError(w, r, http.StatusConflict, "GitHub confirmed that access is absent. Cleanup was not queued.")
			return
		}
	}
	if err := s.Onboard.RetryGitHubOffboard(r.Context(), v.Proposal, v.Repository, accountID, v.CanRecheckRetry); err != nil {
		s.renderError(w, r, http.StatusConflict, "GitHub cleanup could not be queued. Reload the departure.")
		return
	}
	s.emitAuditWithInviteToken(r, actor, "offboard_github_retry", v.Proposal.ID, "",
		map[string]any{"status": v.Proposal.OffboardGitHubStatus, "checked_at": v.Proposal.OffboardGitHubAt},
		map[string]any{"github_id": accountID, "organization": v.Repository, "recheck_status": recheckStatus}, verified, "ok", "")
	http.Redirect(w, r, "/offboard-verify?person="+url.QueryEscape(v.Proposal.Handle)+"&departure="+url.QueryEscape(v.Proposal.ID), http.StatusSeeOther)
}
