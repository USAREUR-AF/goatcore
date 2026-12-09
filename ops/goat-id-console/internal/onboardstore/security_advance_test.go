package onboardstore

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

func TestSecurityAdvanceRecordingFailureStaysUnresolvedWithoutRetry(t *testing.T) {
	s := openTest(t)
	ctx := t.Context()
	p := newProposalIn(t, s, ProposalOnboarded)
	const intent = `{"state":"queued","github_id":42,"repository":"example-org/notice"}`
	if err := s.QueueSecurityAdvance(ctx, p, intent); err != nil {
		t.Fatal(err)
	}
	// Fail the result write after the simulated upstream invitation succeeds.
	if _, err := s.db.ExecContext(ctx, `ALTER TABLE onboard_proposals ADD CONSTRAINT fixture_recording_failure
		CHECK (repo_grants NOT LIKE '%"state":"invited"%')`); err != nil {
		t.Fatal(err)
	}
	writes := 0
	deliver := func(context.Context, *Proposal, []json.RawMessage) (json.RawMessage, error) {
		writes++
		return json.RawMessage(`{"state":"invited","github_id":42,"repository":"example-org/notice"}`), nil
	}
	if _, err := s.ProcessSecurityAdvance(ctx, p.ID, deliver); err == nil || !strings.Contains(err.Error(), "fixture_recording_failure") || writes != 1 {
		t.Fatalf("result write was not interrupted after delivery: writes=%d, error=%v", writes, err)
	}
	if _, err := s.db.ExecContext(ctx, `ALTER TABLE onboard_proposals DROP CONSTRAINT fixture_recording_failure`); err != nil {
		t.Fatal(err)
	}
	if next, err := s.ProcessSecurityAdvance(ctx, "", deliver); next != nil || err != nil || writes != 1 {
		t.Fatalf("worker retried an unresolved result: writes=%d, proposal=%+v, error=%v", writes, next, err)
	}
	if err := s.QueueSecurityAdvance(ctx, p, intent); err == nil {
		t.Fatal("an approval prepared before the unresolved result could queue another invitation")
	}
	if ok, err := s.MarkOffboardedFrom(ctx, p.ID, "admin@example.org", "manual cut"); !ok || err != nil {
		t.Fatalf("mark offboarded: %v, %v", ok, err)
	}
	departed, err := s.GetProposal(ctx, p.ID)
	if err != nil || departed.SecurityAdvancePending != "" ||
		!strings.Contains(departed.RepoGrantsJSON, `"state":"unresolved"`) ||
		!strings.Contains(departed.RepoGrantsJSON, `"github_id":42`) {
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
	if err := s.QueueSecurityAdvance(ctx, p, `{"state":"queued","github_id":42,"repository":"example-org/notice"}`); err != nil {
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
	if err != nil || got.SecurityAdvancePending != "" ||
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
	p.RepoGrantsJSON = "[" + historical + "]"
	if err := s.QueueSecurityAdvance(t.Context(), p, `{"state":"queued"}`); err != nil {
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
	if err := owner.ApproveReviewedProposal(ctx, p, "admin", "", "{}"); err != nil {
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

func TestDeparturePreventsDeliveryOfQueuedSecurityAdvance(t *testing.T) {
	s := openTest(t)
	ctx := t.Context()
	p := newProposalIn(t, s, ProposalOnboarded)
	const intent = `{"state":"queued","github_id":42,"repository":"example-org/notice"}`
	if err := s.QueueSecurityAdvance(ctx, p, intent); err != nil {
		t.Fatal(err)
	}
	d := Departure{Class: DepartureLeftService, Effective: "2026-12-01"}
	if queued, err := s.RequestOffboardDeparture(ctx, p.ID, "admin@example.org", "", d); err != nil || !queued {
		t.Fatalf("queue departure: queued=%v err=%v", queued, err)
	}
	if next, err := s.ProcessSecurityAdvance(ctx, "", func(context.Context, *Proposal, []json.RawMessage) (json.RawMessage, error) {
		t.Fatal("invitation sent after departure")
		return nil, nil
	}); next != nil || err != nil {
		t.Fatalf("process security advance: proposal=%+v err=%v", next, err)
	}
}
