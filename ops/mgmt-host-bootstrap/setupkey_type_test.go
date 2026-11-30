package main

import (
	"testing"
	"time"
)

// A setup key is single-use by default, reusable only with a usage bound,
// and always expires.
func TestSetupKeyType(t *testing.T) {
	cases := []struct {
		usage   int
		ttl     time.Duration
		want    string
		refused bool
	}{
		{1, time.Hour, "one-off", false},
		{10, 2160 * time.Hour, "reusable", false},
		{0, time.Hour, "", true},
		{-3, time.Hour, "", true},
		{1, 0, "", true},
		{5, -time.Minute, "", true},
	}
	for _, c := range cases {
		got, err := setupKeyType(c.usage, c.ttl)
		if c.refused {
			if err == nil {
				t.Errorf("usage=%d ttl=%s: want a refusal, got %q", c.usage, c.ttl, got)
			}
			continue
		}
		if err != nil || got != c.want {
			t.Errorf("usage=%d ttl=%s: got %q, %v; want %q", c.usage, c.ttl, got, err, c.want)
		}
	}
}
