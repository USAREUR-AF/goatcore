package onboardstore

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"
)

var ErrSecurityAdvanceQueued = errors.New("the person or invitation changed; reload the record")

// ApproveReviewedProposal binds an optional invitation to the same write
// that admits the proposal to the runner. A failed approval leaves no intent.
func (s *Store) ApproveReviewedProposal(ctx context.Context, p *Proposal, actor, note, intent string) error {
	owned, args := s.ownerFilter("owner_site", []any{ProposalApproved, actor, time.Now().Unix(), note, intent,
		p.ID, ProposalSponsorApproved, p.Email, p.Handle, p.ManifestJSON})
	res, err := s.execAdmitted7788(ctx, p.ID, ProposalApproved,
		`UPDATE onboard_proposals SET status=$1, decided_by=$2, decided_at=$3, note=$4, security_advance_pending=$5
		  WHERE id=$6 AND status=$7 AND email=$8 AND handle=$9 AND manifest_json=$10`+owned, args...)
	if err != nil {
		return err
	}
	n, err := res.RowsAffected()
	if err == nil && n != 1 {
		return s.noRowErr(ctx, "onboard_proposals", p.ID, ErrNotFound)
	}
	return err
}

// QueueSecurityAdvance records the verified binding before any call to GitHub.
// The same record is available for cleanup if delivery is interrupted.
func (s *Store) QueueSecurityAdvance(ctx context.Context, p *Proposal, intent string) error {
	owned, args := s.ownerFilter("owner_site", []any{intent, p.ID, p.Email, p.Handle, p.ManifestJSON, ProposalOnboarded, ProposalEnrolled, p.RepoGrantsJSON})
	res, err := s.db.ExecContext(ctx, `UPDATE onboard_proposals
		SET security_advance_pending=$1
		WHERE id=$2 AND email=$3 AND handle=$4 AND manifest_json=$5 AND status IN ($6,$7)
		  AND security_advance_pending='' AND repo_grants=COALESCE(NULLIF($8,''),'[]')`+owned, args...)
	if err != nil {
		return err
	}
	n, err := res.RowsAffected()
	if err == nil && n != 1 {
		return s.noRowErr(ctx, "onboard_proposals", p.ID, ErrSecurityAdvanceQueued)
	}
	return err
}

// ProcessSecurityAdvance sends an already queued invitation. An empty id
// selects the next ready invitation, including after a console restart.
func (s *Store) ProcessSecurityAdvance(ctx context.Context, id string, apply func(context.Context, *Proposal, []json.RawMessage) (json.RawMessage, error)) (*Proposal, error) {
	p, records, marker, err := s.claimSecurityAdvance(ctx, id)
	if err != nil || p == nil {
		return nil, err
	}

	// Recheck the proposal under lock before GitHub access. Offboarding or a
	// newer approval could have arrived after the claim committed.
	tx, err := s.db.BeginTxx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback() //nolint:errcheck // A committed transaction has nothing to roll back.
	var current Proposal
	owned, args := s.ownerFilter("owner_site", []any{p.ID, ProposalOnboarded, ProposalEnrolled, marker})
	err = tx.GetContext(ctx, &current, `SELECT * FROM onboard_proposals
		WHERE id=$1 AND status IN ($2,$3) AND repo_grants=$4 AND security_advance_pending=''`+owned+
		` FOR UPDATE`, args...)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	current.SecurityAdvancePending = p.SecurityAdvancePending
	record, err := apply(ctx, &current, records)
	if err != nil {
		return nil, err
	}
	if !json.Valid(record) {
		return nil, errors.New("the new grant record is invalid")
	}
	encoded, err := json.Marshal(append(records, record))
	if err != nil {
		return nil, err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE onboard_proposals SET repo_grants=$1 WHERE id=$2`, string(encoded), p.ID); err != nil {
		return nil, err
	}
	if err := tx.Commit(); err != nil {
		return nil, err
	}
	return &current, nil
}

// Commit a reviewable outcome and consume the queue entry before making an
// external write. A crash or uncertain commit can leave this marker in the
// history, but can never make that approval eligible for background delivery.
func (s *Store) claimSecurityAdvance(ctx context.Context, id string) (*Proposal, []json.RawMessage, string, error) {
	tx, err := s.db.BeginTxx(ctx, nil)
	if err != nil {
		return nil, nil, "", err
	}
	defer tx.Rollback() //nolint:errcheck // A committed transaction has nothing to roll back.
	var p Proposal
	owned, args := s.ownerFilter("owner_site", []any{ProposalOnboarded, ProposalEnrolled, id})
	err = tx.GetContext(ctx, &p, `SELECT * FROM onboard_proposals
	    WHERE security_advance_pending<>'' AND status IN ($1,$2) AND ($3='' OR id=$3)`+owned+
		` ORDER BY decided_at,id LIMIT 1 FOR UPDATE SKIP LOCKED`, args...)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil, "", nil
	}
	if err != nil {
		return nil, nil, "", err
	}
	var records []json.RawMessage
	if err := json.Unmarshal([]byte(p.RepoGrantsJSON), &records); err != nil {
		return nil, nil, "", errors.New("the existing grant history is unreadable")
	}
	var intent map[string]json.RawMessage
	if err := json.Unmarshal([]byte(p.SecurityAdvancePending), &intent); err != nil || intent == nil {
		return nil, nil, "", errors.New("the approved security-notice invitation is unreadable")
	}
	intent["state"] = json.RawMessage(`"unresolved"`)
	record, err := json.Marshal(intent)
	if err != nil {
		return nil, nil, "", err
	}
	encoded, err := json.Marshal(append(records, record))
	if err != nil {
		return nil, nil, "", err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE onboard_proposals SET repo_grants=$1, security_advance_pending='' WHERE id=$2`, string(encoded), p.ID); err != nil {
		return nil, nil, "", err
	}
	if err := tx.Commit(); err != nil {
		return nil, nil, "", err
	}
	return &p, records, string(encoded), nil
}
