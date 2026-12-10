package handlers

import (
	"strings"
	"testing"
	"time"
)

// The notice names the account, who made the code, who approved it and when
// it expires, and carries nothing that could be the code.
func TestRecoveryMintNoticeEmail(t *testing.T) {
	at := time.Date(2026, 12, 10, 14, 5, 0, 0, time.UTC)
	subject, body := recoveryMintNoticeEmail("u@example.org", "pa@example.org", "pa2@example.org", at, at.Add(24*time.Hour))
	if subject == "" {
		t.Fatal("no subject")
	}
	for _, want := range []string{"u@example.org", "pa@example.org", "pa2@example.org approved it", "2026-12-10 14:05 UTC", "2026-12-11 14:05 UTC", "does not carry the code"} {
		if !strings.Contains(body, want) {
			t.Fatalf("body lacks %q:\n%s", want, body)
		}
	}
	_, body = recoveryMintNoticeEmail("u@example.org", "pa@example.org", "", at, at.Add(time.Hour))
	if strings.Contains(body, "approved it") {
		t.Fatalf("an unapproved mint names an approver:\n%s", body)
	}
}
