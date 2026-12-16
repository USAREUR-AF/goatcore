package api_test

import (
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/pubsubstate"
	"github.com/usareur-af/goatcore/ops/goat-zenoh-portal/internal/registry"
)

func TestPubsubApply(t *testing.T) {
	bin := filepath.Join(t.TempDir(), "pubsub-apply")
	if out, err := exec.Command("go", "build", "-o", bin, "../../cmd/pubsub-apply").CombinedOutput(); err != nil {
		t.Fatalf("build pubsub-apply: %v: %s", err, out)
	}
	var root string
	write := func(t *testing.T, state map[string]*pubsubstate.VendorState) {
		t.Helper()
		if _, err := pubsubstate.WriteRepo(root, state, "test", 1); err != nil {
			t.Fatal(err)
		}
	}
	run := func(t *testing.T, url, key string, want int, flags ...string) string {
		t.Helper()
		args := []string{"--from", root, "--portal-url", url, "--api-key", key}
		cmd := exec.Command(bin, append(args, flags...)...)
		out, err := cmd.CombinedOutput()
		if cmd.ProcessState == nil || cmd.ProcessState.ExitCode() != want {
			t.Fatalf("flags %v: want exit %d, got %v: %s", flags, want, err, out)
		}
		return string(out)
	}
	const operator = "dev-operator-key"
	t.Run("preflight", func(t *testing.T) {
		root = t.TempDir()
		var calls atomic.Int32
		srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			calls.Add(1)
			w.WriteHeader(http.StatusInternalServerError)
		}))
		defer srv.Close()
		write(t, nil)
		if !strings.Contains(run(t, srv.URL, operator, 1), "--allow-empty") {
			t.Fatal("missing confirmation guidance")
		}
		if err := os.Rename(filepath.Join(root, "vendors"), filepath.Join(root, "old")); err != nil {
			t.Fatal(err)
		}
		for _, flags := range [][]string{nil, {"--scope", "alpha"}, {"--dry-run"}, {"--allow-empty"}} {
			run(t, srv.URL, operator, 1, flags...)
		}
		write(t, nil)
		if err := os.WriteFile(filepath.Join(root, "vendors", ".empty"), []byte("unexpected"), 0600); err != nil {
			t.Fatal(err)
		}
		run(t, srv.URL, operator, 1, "--allow-empty")
		root = filepath.Join(t.TempDir(), "missing")
		run(t, srv.URL, operator, 1, "--allow-empty")
		if calls.Load() != 0 {
			t.Fatalf("invalid input reached portal %d times", calls.Load())
		}
	})
	// The mirror extracts a tarball and stages it in Git. Empty directories
	// disappear on checkout, so exercise both transports with a real export.
	t.Run("mirror", func(t *testing.T) {
		srv := newTestServer(t)
		res := doJSON(t, srv.Client(), http.MethodGet, srv.URL+"/api/admin/snapshot", operator, nil)
		defer res.Body.Close()
		if res.StatusCode != http.StatusOK {
			t.Fatalf("snapshot: HTTP %d", res.StatusCode)
		}
		export, checkout := t.TempDir(), t.TempDir()
		unpack := exec.Command("tar", "xzf", "-", "-C", export, "--strip-components=1")
		unpack.Stdin = res.Body
		if out, err := unpack.CombinedOutput(); err != nil {
			t.Fatalf("extract snapshot: %v: %s", err, out)
		}
		for _, args := range [][]string{{"init", "-q"}, {"add", "-A"}, {"checkout-index", "-a", "--prefix=" + checkout + "/"}} {
			cmd := exec.Command("git", args...)
			cmd.Dir = export
			// Do not inherit a developer's Git index or working tree.
			cmd.Env = []string{"PATH=" + os.Getenv("PATH"), "GIT_CONFIG_NOSYSTEM=1", "GIT_CONFIG_GLOBAL=" + os.DevNull}
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("git %v: %v: %s", args, err, out)
			}
		}
		for _, dir := range []string{export, checkout} {
			state, err := pubsubstate.ReadRepo(dir)
			if err != nil || len(state) != 0 {
				t.Fatalf("%s: expected empty export, got %d vendors, %v", dir, len(state), err)
			}
		}
	})
	t.Run("portal", func(t *testing.T) {
		root = t.TempDir()
		srv, _, reg := newTestServerWithRegistry(t, nil)
		ctx := t.Context()
		client, err := pubsubstate.NewClient(srv.URL, operator)
		if err != nil {
			t.Fatal(err)
		}
		seed := func(prefix string) int64 {
			t.Helper()
			if err := client.CreateVendor(ctx, prefix, prefix, false, true); err != nil {
				t.Fatal(err)
			}
			id, err := client.CreateTopic(ctx, prefix, pubsubstate.TopicDoc{KeyPattern: prefix + "/sample/v1", Format: "json"})
			if err != nil || id == 0 {
				t.Fatalf("seed %s: %v", prefix, err)
			}
			return id
		}
		alpha, beta := seed("alpha"), seed("beta")
		checkTopic := func(id int64, retired bool) {
			t.Helper()
			topic, err := reg.GetTopic(ctx, id)
			if err != nil || (topic.RetiredAt != nil) != retired {
				t.Fatalf("topic %d: want retired=%t, got %+v, %v", id, retired, topic, err)
			}
		}
		checkGone := func(prefix string) {
			t.Helper()
			if _, err := reg.GetVendor(ctx, prefix); !errors.Is(err, registry.ErrNotFound) {
				t.Fatalf("%s still present or lookup failed: %v", prefix, err)
			}
		}
		run(t, srv.URL, operator, 1)
		write(t, nil)
		run(t, srv.URL, operator, 1)
		run(t, srv.URL, "invalid", 1, "--allow-empty")
		run(t, srv.URL, operator, 2, "--dry-run")
		checkTopic(alpha, false)
		checkTopic(beta, false)
		// Remove only alpha's topic. The vendor and retired row must survive.
		write(t, map[string]*pubsubstate.VendorState{"alpha": {Vendor: pubsubstate.VendorDoc{Prefix: "alpha", DisplayName: "alpha"}}})
		run(t, srv.URL, operator, 0, "--scope", "alpha")
		checkTopic(alpha, true)
		checkTopic(beta, false)
		if _, err := reg.GetVendor(ctx, "alpha"); err != nil {
			t.Fatal(err)
		}
		// The registry refuses vendor deletion until its active topic is retired.
		write(t, nil)
		out := run(t, srv.URL, operator, 0, "--allow-empty", "--scope", "beta")
		if !strings.Contains(out, "retire-topic") || !strings.Contains(out, "delete-vendor") {
			t.Fatal("missing retirement or vendor deletion")
		}
		checkGone("beta")
		checkTopic(alpha, true)
		run(t, srv.URL, operator, 0, "--allow-empty")
		checkGone("alpha")
		run(t, srv.URL, operator, 0, "--dry-run")
		if !strings.Contains(run(t, srv.URL, operator, 0, "--allow-empty"), "no changes") {
			t.Fatal("repeat apply was not a no-op")
		}
	})
}
