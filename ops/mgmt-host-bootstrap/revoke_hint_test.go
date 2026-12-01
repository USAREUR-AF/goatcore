package main

import (
	"strings"
	"testing"
)

// revoke-peer runs on the management host, so it names the command that removes
// the peer's records from the goatnet's checkout.
func TestForgetRecordsHintNamesTheCommand(t *testing.T) {
	for _, c := range []struct{ id, ip, want string }{
		{"cn0abc", `"100.127.4.9"`, "ops/scripts/forget-peer-records.py --peer-id cn0abc --ip 100.127.4.9\n"},
		{"cn0abc", "100.127.4.9", "--peer-id cn0abc --ip 100.127.4.9\n"},
		{"cn0abc", "", "ops/scripts/forget-peer-records.py --peer-id cn0abc\n"},
		{"cn0abc", "not an address", "--peer-id cn0abc\n"},
	} {
		got := forgetRecordsHint(c.id, c.ip)
		if !strings.HasSuffix(got, c.want) || !strings.Contains(got, "outlive it") {
			t.Errorf("forgetRecordsHint(%q, %q) = %q, want it to end %q", c.id, c.ip, got, c.want)
		}
	}
}
