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

// A spent single-use key is never rotated back into use; an unused one, and a
// reusable one, may be.
func TestRotateRefusesASpentSingleUseKey(t *testing.T) {
	if rotateRefusal("one-off", 1) == nil {
		t.Error("a used single-use key was allowed to rotate")
	}
	if err := rotateRefusal("one-off", 0); err != nil {
		t.Errorf("an unused single-use key: %v", err)
	}
	if err := rotateRefusal("reusable", 4); err != nil {
		t.Errorf("a reusable key: %v", err)
	}
}
