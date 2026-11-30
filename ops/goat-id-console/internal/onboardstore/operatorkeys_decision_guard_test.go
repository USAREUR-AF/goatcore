package onboardstore

import (
	"context"
	"errors"
	"testing"
)

// A decision changes a key only while it is still requested: a revoke that
// lands between the decision's read and its write is kept, and the decision
// reports the state it found.
func TestOperatorKeyDecisionLeavesAKeyRevokedSinceItsRead(t *testing.T) {
	for _, tc := range []struct {
		name   string
		decide func(s *Store, id string) error
	}{
		{"approve", func(s *Store, id string) error {
			_, err := s.ApproveOperatorKey(context.Background(), id, "admin-two", nil)
			return err
		}},
		{"reject", func(s *Store, id string) error {
			_, err := s.RejectOperatorKey(context.Background(), id, "admin-two", "no", nil)
			return err
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			s := openTest(t)
			row, err := s.RequestOperatorKey(ctx, &OperatorKey{Handle: "ada", Env: "zagros"})
			if err != nil {
				t.Fatalf("request: %v", err)
			}
			operatorKeyBeforeDecisionWrite = func(id string) {
				if _, err := s.RevokeOperatorKey(ctx, id, "admin-one", "revoked meanwhile"); err != nil {
					t.Errorf("revoke in the gap: %v", err)
				}
			}
			t.Cleanup(func() { operatorKeyBeforeDecisionWrite = nil })

			if err := tc.decide(s, row.ID); !errors.Is(err, ErrOperatorKeyWrongState) {
				t.Fatalf("%s after a revoke: err = %v, want ErrOperatorKeyWrongState", tc.name, err)
			}
			got, err := s.OperatorKey(ctx, row.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.Status != OperatorKeyRevoked || got.Fingerprint != "" || got.Secret != "" {
				t.Fatalf("key after the %s = status %q fingerprint %q secret set %v; want revoked with nothing minted",
					tc.name, got.Status, got.Fingerprint, got.Secret != "")
			}
		})
	}
}
