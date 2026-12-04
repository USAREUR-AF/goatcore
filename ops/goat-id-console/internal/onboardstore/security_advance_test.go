package onboardstore

import (
	"context"
	"encoding/json"
	"errors"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

func TestInterruptedSecurityAdvanceKeepsCleanupScopeWithoutCredentials(t *testing.T) {
	s := openTest(t)
	ctx := t.Context()
	p := newProposalIn(t, s, ProposalOnboarded)
	const intent = `{"state":"queued","github_id":42,"repository":"example-org/notice"}`
	if err := s.QueueSecurityAdvance(ctx, p, intent, "example-org"); err != nil {
		t.Fatal(err)
	}
	interrupted := errors.New("delivery interrupted")
	if _, err := s.ProcessSecurityAdvance(ctx, p.ID, func(context.Context, *Proposal, []json.RawMessage) (json.RawMessage, error) {
		return nil, interrupted
	}); !errors.Is(err, interrupted) {
		t.Fatalf("interrupted delivery: %v", err)
	}
	if ok, err := s.MarkOffboardedFrom(ctx, p.ID, "admin@example.org", "manual cut", ""); !ok || err != nil {
		t.Fatalf("mark offboarded: %v, %v", ok, err)
	}
	departed, err := s.GetProposal(ctx, p.ID)
	if err != nil || departed.OffboardGitHubOrg != "example-org" ||
		departed.OffboardGitHubStatus != GitHubOffboardOpen || departed.SecurityAdvancePending != intent {
		t.Fatalf("departure lost its verified binding: %+v, %v", departed, err)
	}
}

func TestRestorePreservesTheBindingFromAnInterruptedInvitation(t *testing.T) {
	s := openTest(t)
	ctx := t.Context()
	p := &Proposal{Handle: "legacy", Email: "legacy@example.test", Env: "zagros",
		Status: ProposalOnboarded, ManifestJSON: validRestoreManifest}
	if err := s.CreateProposal(ctx, p); err != nil {
		t.Fatal(err)
	}
	if err := s.QueueSecurityAdvance(ctx, p, `{"state":"queued","github_id":42,"repository":"example-org/notice"}`, "example-org"); err != nil {
		t.Fatal(err)
	}
	if ok, err := s.ArchiveProposal(ctx, p.ID, "left"); !ok || err != nil {
		t.Fatalf("archive: %v, %v", ok, err)
	}
	if ok, err := s.RestoreProposal(ctx, p.ID, "admin@example.org"); !ok || err != nil {
		t.Fatalf("restore: %v, %v", ok, err)
	}
	got, err := s.GetProposal(ctx, p.ID)
	var records []struct {
		State string `json:"state"`
		ID    int64  `json:"github_id"`
	}
	if err != nil || got.SecurityAdvancePending != "" || got.OffboardGitHubOrg != "example-org" ||
		json.Unmarshal([]byte(got.RepoGrantsJSON), &records) != nil || len(records) != 1 ||
		records[0].State != "unresolved" || records[0].ID != 42 {
		t.Fatalf("restore lost the binding or left the delivery queued: %+v, %v", got, err)
	}
}

func TestSecurityAdvanceHistoryAppendsAndInactiveRowsRefuseBeforeCallback(t *testing.T) {
	s := openTest(t)
	p := &Proposal{Sponsor: "admin", Env: "zagros", Handle: "example-person", Email: "person@example.org",
		Status: ProposalOnboarded, ManifestJSON: `{"identity":{"github":"historical"}}`}
	if err := s.CreateProposal(t.Context(), p); err != nil {
		t.Fatal(err)
	}
	historical := `{"Owner":"example-org","Repo":"former-repository","custom_history":"keep"}`
	if _, err := s.db.ExecContext(t.Context(), `UPDATE onboard_proposals SET repo_grants=$1 WHERE id=$2`, "["+historical+"]", p.ID); err != nil {
		t.Fatal(err)
	}
	if err := s.QueueSecurityAdvance(t.Context(), p, `{"state":"queued"}`, "example-org"); err != nil {
		t.Fatal(err)
	}
	if _, err := s.ProcessSecurityAdvance(t.Context(), p.ID, func(_ context.Context, _ *Proposal, history []json.RawMessage) (json.RawMessage, error) {
		if len(history) != 1 || string(history[0]) != historical {
			t.Fatalf("historical record changed: %s", history)
		}
		return json.RawMessage(`{"source":"security-advance-explicit","github_id":42,"state":"invited"}`), nil
	}); err != nil {
		t.Fatal(err)
	}
	got, err := s.GetProposal(t.Context(), p.ID)
	if err != nil || got.ManifestJSON != p.ManifestJSON {
		t.Fatalf("manifest changed: %+v %v", got, err)
	}
	var records []json.RawMessage
	if err := json.Unmarshal([]byte(got.RepoGrantsJSON), &records); err != nil || len(records) != 2 || string(records[0]) != historical {
		t.Fatalf("history was not preserved: %s %v", got.RepoGrantsJSON, err)
	}
	if err := s.SetProposalStatus(t.Context(), p.ID, ProposalOffboarded); err != nil {
		t.Fatal(err)
	}
	next, err := s.ProcessSecurityAdvance(t.Context(), p.ID, func(context.Context, *Proposal, []json.RawMessage) (json.RawMessage, error) {
		t.Fatal("inactive row reached the grant callback")
		return nil, nil
	})
	if next != nil || err != nil {
		t.Fatalf("inactive row: %+v, %v", next, err)
	}
}

func TestProcessSecurityAdvanceUsesProposalOwner(t *testing.T) {
	ctx := t.Context()
	dsn := pgtest.DSN(t)
	hub := openAt(t, dsn, siteHub)
	owner := openAt(t, dsn, siteOther)
	p := newProposalIn(t, owner, ProposalSponsorApproved)
	if err := owner.ApproveReviewedProposal(ctx, p, "admin", "", "{}", "example-org"); err != nil {
		t.Fatal(err)
	}
	if err := owner.SetProposalStatus(ctx, p.ID, ProposalOnboarded); err != nil {
		t.Fatal(err)
	}
	unexpected := func(context.Context, *Proposal, []json.RawMessage) (json.RawMessage, error) {
		t.Fatal("the hub tried to send an invitation for a record owned by another site")
		return nil, nil
	}
	if got, err := hub.ProcessSecurityAdvance(ctx, "", unexpected); got != nil || err != nil {
		t.Fatalf("hub processed a record owned elsewhere: %+v, %v", got, err)
	}
	got, err := owner.ProcessSecurityAdvance(ctx, "", func(context.Context, *Proposal, []json.RawMessage) (json.RawMessage, error) {
		return json.RawMessage("{}"), nil
	})
	if got == nil || got.ID != p.ID || err != nil {
		t.Fatalf("owner did not process its queued invitation: %+v, %v", got, err)
	}
}
