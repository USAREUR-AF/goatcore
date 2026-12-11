package config

import (
	"strings"
	"testing"
	"time"
)

// The leaf validity comes from the environment or a flag; zero means
// certmint's default (8760h), and a value Go cannot parse, such as "90d",
// stops the start instead of silently taking the default.
func TestLeafValidity(t *testing.T) {
	cfg, err := LoadFromFlags(nil)
	if err != nil {
		t.Fatal(err)
	}
	if cfg.LeafValidity != 0 {
		t.Fatalf("unset leaf validity = %v, want 0 (certmint's default)", cfg.LeafValidity)
	}
	t.Setenv("PORTAL_LEAF_VALIDITY", "2160h")
	if cfg, err = LoadFromFlags(nil); err != nil || cfg.LeafValidity != 90*24*time.Hour {
		t.Fatalf("PORTAL_LEAF_VALIDITY=2160h: %v %v", cfg.LeafValidity, err)
	}
	t.Setenv("PORTAL_LEAF_VALIDITY", "90d")
	if _, err := LoadFromFlags(nil); err == nil || !strings.Contains(err.Error(), "PORTAL_LEAF_VALIDITY") {
		t.Fatalf("PORTAL_LEAF_VALIDITY=90d: want an error naming the variable, got %v", err)
	}
}
