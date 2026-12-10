package onboardstore

import (
	"context"
	"errors"
	"strings"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/pgtest"
)

// The two-person rule refuses the requester and the subject under any
// spelling, and anyone it cannot compare; it admits a provably different
// person.
func TestRecoveryApprovalCheck(t *testing.T) {
	r := &RecoveryRequest{Subject: "11111111-2222-3333-4444-555555555555", SubjectEmail: "subject@example.org", Requester: "sponsor@example.org"}
	for _, tc := range []struct {
		name     string
		approver []string
		want     error
	}{
		{"a different administrator", []string{"iam@example.org"}, nil},
		{"the requester", []string{"sponsor@example.org"}, ErrRecoveryApproverIsParty},
		{"the requester in capitals with a plus tag", []string{"Sponsor+x@Example.org"}, ErrRecoveryApproverIsParty},
		{"the subject by address", []string{"iam@example.org", "subject@example.org"}, ErrRecoveryApproverIsParty},
		{"the subject by identity id", []string{"iam@example.org", "11111111-2222-3333-4444-555555555555"}, ErrRecoveryApproverIsParty},
		{"no identity", nil, ErrRecoveryApproverUnknown},
		{"known only by a handle", []string{"someone"}, ErrRecoveryApproverUnknown},
	} {
		t.Run(tc.name, func(t *testing.T) {
			err := RecoveryApprovalCheck(r, tc.approver)
			if tc.want == nil && err != nil || tc.want != nil && !errors.Is(err, tc.want) {
				t.Fatalf("RecoveryApprovalCheck(%v) = %v, want %v", tc.approver, err, tc.want)
			}
		})
	}
}

func openRecoveryRequestStore(t *testing.T) *Store {
	t.Helper()
	s, err := Open(pgtest.DSN(t))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = s.Close() })
	return s
}

// A request is approved by a second person, then released once by its
// requester; every other order or person is refused, and no row changes.
func TestRecoveryRequestApproveThenUseOnce(t *testing.T) {
	ctx := context.Background()
	s := openRecoveryRequestStore(t)
	id, err := s.CreateRecoveryRequest(ctx, RecoveryRequest{Subject: "id-1", SubjectEmail: "subject@example.org",
		Requester: "sponsor@example.org", Reason: "re-bind", RequestedAt: 100, ExpiresAt: 1000})
	if err != nil {
		t.Fatal(err)
	}
	sponsor := []string{"sponsor@example.org"}
	if _, err := s.UseRecoveryRequest(ctx, id, sponsor, 200); !errors.Is(err, ErrRecoveryNotApproved) {
		t.Fatalf("use before approval: %v", err)
	}
	if err := s.ApproveRecoveryRequest(ctx, id, "sponsor@example.org", nil, 200); !errors.Is(err, ErrRecoveryApproverIsParty) {
		t.Fatalf("requester approves own request: %v", err)
	}
	if err := s.ApproveRecoveryRequest(ctx, id, "iam@example.org", nil, 200); err != nil {
		t.Fatal(err)
	}
	if err := s.ApproveRecoveryRequest(ctx, id, "iam2@example.org", nil, 210); !errors.Is(err, ErrRecoveryAlreadyApproved) {
		t.Fatalf("second approval at the same site: %v", err)
	}
	if _, err := s.UseRecoveryRequest(ctx, id, []string{"iam@example.org"}, 220); !errors.Is(err, ErrRecoveryNotRequester) {
		t.Fatalf("approver releases: %v", err)
	}
	r, err := s.UseRecoveryRequest(ctx, id, sponsor, 230)
	if err != nil {
		t.Fatal(err)
	}
	if r.Approver != "iam@example.org" || !r.UsedHere {
		t.Fatalf("released request: %+v", r)
	}
	if _, err := s.UseRecoveryRequest(ctx, id, sponsor, 240); !errors.Is(err, ErrRecoveryAlreadyUsed) {
		t.Fatalf("second release: %v", err)
	}
	for _, tb := range RecoveryRequestTables {
		_, err := s.db.ExecContext(ctx, `DELETE FROM `+tb)
		if err == nil || !strings.Contains(err.Error(), "insert-only") {
			t.Fatalf("DELETE FROM %s: want the insert-only refusal, got %v", tb, err)
		}
	}
}

// An expired request is neither approved nor released, and drops out of the
// pending list.
func TestRecoveryRequestExpires(t *testing.T) {
	ctx := context.Background()
	s := openRecoveryRequestStore(t)
	id, err := s.CreateRecoveryRequest(ctx, RecoveryRequest{Subject: "id-1", Requester: "sponsor@example.org",
		Reason: "re-bind", RequestedAt: 100, ExpiresAt: 200})
	if err != nil {
		t.Fatal(err)
	}
	if err := s.ApproveRecoveryRequest(ctx, id, "iam@example.org", nil, 200); !errors.Is(err, ErrRecoveryRequestExpired) {
		t.Fatalf("approve at expiry: %v", err)
	}
	pending, err := s.PendingRecoveryRequests(ctx, 150)
	if err != nil || len(pending) != 1 {
		t.Fatalf("pending before expiry: %v %v", pending, err)
	}
	if pending, _ := s.PendingRecoveryRequests(ctx, 200); len(pending) != 0 {
		t.Fatalf("pending at expiry: %v", pending)
	}
	if _, err := s.CreateRecoveryRequest(ctx, RecoveryRequest{Subject: "id-1", Requester: "s@example.org", Reason: "r", RequestedAt: 5, ExpiresAt: 5}); err == nil {
		t.Fatal("a request that expires when it is made was written")
	}
}
