package onboardstore

import (
	"context"
	"database/sql"
	"errors"
	"time"

	"github.com/jmoiron/sqlx"
)

// Keep the recorded organization across retries and redeploys. A manual mark
// records the outstanding step without authorizing a new GitHub removal.
func departureGitHubUpdate(orgArg string, queue bool) string {
	required := "(" + orgArg + " <> '' OR offboard_github_org <> '' OR security_advance_pending <> '' OR offboard_github_status <> '')"
	scope := `offboard_github_org = COALESCE(NULLIF(offboard_github_org, ''), ` + orgArg + `),`
	if queue {
		return scope + `
			offboard_github_status = CASE WHEN ` + required + ` THEN 'pending' ELSE offboard_github_status END,
			offboard_github_note = '',
			offboard_github_checked_at = 0`
	}
	return scope + `
		offboard_github_status = CASE WHEN ` + required + ` AND offboard_github_status = '' THEN 'open'
			ELSE offboard_github_status END`
}

const (
	GitHubOffboardPending  = "pending"
	GitHubOffboardOpen     = "open"
	GitHubOffboardPresent  = "present"
	GitHubOffboardVerified = "verified"
)

// RetryGitHubOffboard queues only the GitHub step. A confirmed account can be
// supplied for a legacy departure with no portal grant record.
func (s *Store) RetryGitHubOffboard(ctx context.Context, p *Proposal, org string, accountID int64, rechecked bool) error {
	res, err := s.db.ExecContext(ctx, `UPDATE onboard_proposals
		SET offboard_github_status=$1, offboard_github_note='', offboard_github_checked_at=0,
		    offboard_github_org=COALESCE(NULLIF(offboard_github_org,''),$10),
		    offboard_github_id=CASE WHEN $2::bigint > 0 THEN $2 ELSE offboard_github_id END
		WHERE id=$3 AND email=$4 AND handle=$5 AND status IN ($6,$7)
		AND ($2::bigint = 0 OR offboard_github_id IN (0,$2))
		AND (offboard_github_org='' OR lower(offboard_github_org)=lower($10))
		AND (offboard_github_status IN ('',$8,$9) OR
		     ($11 AND offboard_github_status=$12 AND offboard_github_checked_at=$13
		      AND repo_grants=$14 AND security_advance_pending=$15 AND offboard_github_id=$16))`,
		GitHubOffboardPending, accountID, p.ID, p.Email, p.Handle, ProposalOffboarded, ProposalOffboardFailed,
		GitHubOffboardOpen, GitHubOffboardPresent, org, rechecked, GitHubOffboardVerified, p.OffboardGitHubAt,
		p.RepoGrantsJSON, p.SecurityAdvancePending, p.OffboardGitHubID)
	if err != nil {
		return err
	}
	n, err := res.RowsAffected()
	if err == nil && n == 0 {
		return ErrFinishNotDeparted
	}
	return err
}

// ProcessGitHubOffboard picks one durable cleanup from an already attempted
// goatnet cut. A row lock keeps two consoles or a retry from interleaving
// removals. A crash rolls back the local result; the next run checks GitHub
// again, so a deletion already applied can be read back safely.
func (s *Store) ProcessGitHubOffboard(ctx context.Context, apply func(context.Context, *Proposal, []Proposal) (status, note string)) (*Proposal, error) {
	tx, err := s.db.BeginTxx(ctx, nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback() //nolint:errcheck // Committed transactions have nothing to roll back.
	var p Proposal
	err = tx.GetContext(ctx, &p, `SELECT * FROM onboard_proposals
		WHERE offboard_github_status=$1 AND status IN ($2,$3)
		ORDER BY offboard_requested_at,id LIMIT 1 FOR UPDATE SKIP LOCKED`,
		GitHubOffboardPending, ProposalOffboarded, ProposalOffboardFailed)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if err := lockGitHubAccess(ctx, tx); err != nil {
		return nil, err
	}
	var rejoined bool
	if err := tx.GetContext(ctx, &rejoined, `SELECT EXISTS (SELECT 1 FROM onboard_proposals
		WHERE id<>$1 AND lower(email)=lower($2 COLLATE "C")
		AND (created_at,id)>($3,$1) AND status IN ($4,$5))`,
		p.ID, p.Email, p.CreatedAt, ProposalOnboarded, ProposalEnrolled); err != nil {
		return nil, err
	}
	if rejoined {
		p.OffboardGitHubStatus, p.OffboardGitHubNote = GitHubOffboardOpen, "A newer active onboarding exists. Review this departure before removing repository access."
	} else {
		var active []Proposal
		if err := tx.SelectContext(ctx, &active, `SELECT repo_grants, security_advance_pending, offboard_github_id
		    FROM onboard_proposals WHERE id<>$1 AND status IN ($2,$3)
		    AND (repo_grants<>'[]' OR security_advance_pending<>'' OR offboard_github_id>0)`,
			p.ID, ProposalOnboarded, ProposalEnrolled); err != nil {
			return nil, err
		}
		p.OffboardGitHubStatus, p.OffboardGitHubNote = apply(ctx, &p, active)
	}
	p.OffboardGitHubAt = time.Now().Unix()
	if _, err := tx.ExecContext(ctx, `UPDATE onboard_proposals
		SET offboard_github_status=$1, offboard_github_note=$2, offboard_github_checked_at=$3 WHERE id=$4`,
		p.OffboardGitHubStatus, p.OffboardGitHubNote, p.OffboardGitHubAt, p.ID); err != nil {
		return nil, err
	}
	if err := tx.Commit(); err != nil {
		return nil, err
	}
	return &p, nil
}

// External mutations share one authority at the hub (or single site). A
// GitHub account may occur under different email addresses in this store.
func lockGitHubAccess(ctx context.Context, tx sqlx.ExecerContext) error {
	_, err := tx.ExecContext(ctx, `SELECT pg_advisory_xact_lock(hashtextextended('github-access', 0))`)
	return err
}
