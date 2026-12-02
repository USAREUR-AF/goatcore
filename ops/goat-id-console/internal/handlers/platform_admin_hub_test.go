package handlers

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/siteid"
)

var (
	d10Hub      = siteid.Identity{Site: "site_a", Hub: "site_a"}
	d10AwaySite = siteid.Identity{Site: "site_b", Hub: "site_a"}
)

const d10Refusal = "a platform admin is made only at the goatnet's hub (site_a)"

func isD10(err error) bool { return err != nil && strings.Contains(err.Error(), d10Refusal) }

// ADR 1205 D10 at the console: away from the hub a group change that adds the
// platform tier is refused naming the hub, whoever asks and whatever their
// tier; nothing reaches Kratos. Removing it is not refused for D10. The hub's
// console and a single-site console are unchanged.
func TestPlatformAdminGrantIsRefusedAwayFromTheHub(t *testing.T) {
	req := httptest.NewRequestWithContext(context.Background(), http.MethodPost, "/users/id-2/groups", nil)
	pa := Actor{Email: "admin@example.org", IdentityID: "id-9", Groups: []string{"PLATFORM-ADMIN"}}
	for _, grant := range [][]string{{"PLATFORM-ADMIN"}, {"ADMINS"}, {"IAM-ADMIN", "PLATFORM-ADMIN"}} {
		kc, read := fakeKratos(t, "id-2", "new@example.org", "Robin", nil, "active")
		srv := newUsersAPITestServer(t, kc)
		srv.Cfg.Site = d10AwaySite
		_, err := srv.applyGroupChange(httptest.NewRecorder(), req, tenantIdPKey, "id-2", grant, pa, groupChangeOpts{enforceStepUp: true})
		var gce *groupChangeError
		if !errors.As(err, &gce) || gce.status != http.StatusForbidden || !isD10(err) {
			t.Fatalf("grant of %v away from the hub: err=%v, want 403 naming the hub", grant, err)
		}
		if groups, _ := read(); adminTierRank(groups) >= platformTier {
			t.Fatalf("grant of %v landed in Kratos away from the hub: %v", grant, groups)
		}
	}
	// A service key is refused too (here by its own rule first, and D10
	// would refuse it otherwise).
	kc, _ := fakeKratos(t, "id-2", "new@example.org", "Robin", nil, "active")
	srv := newUsersAPITestServer(t, kc)
	srv.Cfg.Site = d10AwaySite
	if msg := srv.platformGrantAwayFromHub(); !strings.Contains(msg, d10Refusal) || !strings.Contains(msg, "site_b") {
		t.Fatalf("refusal = %q; want it to name the hub and this site", msg)
	}
	// IAM-ADMIN, the highest tier away from the hub, is not refused for D10.
	_, err := srv.applyGroupChange(httptest.NewRecorder(), req, tenantIdPKey, "id-2", []string{"IAM-ADMIN"}, pa, groupChangeOpts{enforceStepUp: true})
	if isD10(err) {
		t.Fatalf("IAM-ADMIN away from the hub refused for D10: %v", err)
	}
	// Removing the platform tier is a revocation: not refused for D10.
	kc, _ = fakeKratos(t, "id-2", "old@example.org", "Sam", []string{"PLATFORM-ADMIN"}, "active")
	srv = newUsersAPITestServer(t, kc)
	srv.Cfg.Site = d10AwaySite
	_, err = srv.applyGroupChange(httptest.NewRecorder(), req, tenantIdPKey, "id-2", nil, pa, groupChangeOpts{enforceStepUp: true})
	if isD10(err) {
		t.Fatalf("removal away from the hub refused for D10: %v", err)
	}
	// At the hub, and on a single-site console, D10 refuses nothing.
	for name, site := range map[string]siteid.Identity{"hub": d10Hub, "single site": {}} {
		kc, _ = fakeKratos(t, "id-2", "new@example.org", "Robin", nil, "active")
		srv = newUsersAPITestServer(t, kc)
		srv.Cfg.Site = site
		_, err = srv.applyGroupChange(httptest.NewRecorder(), req, tenantIdPKey, "id-2", []string{"PLATFORM-ADMIN"}, pa, groupChangeOpts{enforceStepUp: true})
		if isD10(err) {
			t.Fatalf("%s: grant refused for D10: %v", name, err)
		}
	}
}

// Away from the hub nobody puts a platform-tier mint into the queue: not a
// platform admin's approval, not a sponsor's vouch, not a service key. An
// IAM-ADMIN proposal is not refused for D10, and taking a proposal out of
// the queue never is.
func TestPlatformTierApprovalIsRefusedAwayFromTheHub(t *testing.T) {
	kc, _ := fakeKratos(t, "id-2", "new@example.org", "Robin", nil, "active")
	srv := newUsersAPITestServer(t, kc)
	mk := func(groups string) *onboardstore.Proposal {
		return &onboardstore.Proposal{Complete: true, ManifestJSON: `{"ory_site":{"groups":[` + groups + `]}}`}
	}
	platform, iam := mk(`"PLATFORM-ADMIN"`), mk(`"IAM-ADMIN"`)
	base := httptest.NewRequestWithContext(context.Background(), http.MethodPost, "/onboarding/x/approve", nil)
	as := map[string]*http.Request{
		"platform admin": base.WithContext(context.WithValue(base.Context(), ctxKeyActor, Actor{Email: "pa@example.org", Groups: []string{"PLATFORM-ADMIN"}})),
		"sponsor": base.WithContext(context.WithValue(context.WithValue(base.Context(), ctxKeyActor, Actor{Email: "sp@example.org"}),
			ctxKeySponsor, &sponsorSession{Email: "sp@example.org"})),
		"service key": base.WithContext(context.WithValue(base.Context(), ctxKeyOnboardPrincipal, onboardPrincipal{IsOperator: true, Handle: "onboard-runner"})),
	}
	for who, r := range as {
		srv.Cfg.Site = d10AwaySite
		if derr, _ := srv.grantCeilingVr6w(r, platform, nil, true); derr == nil || !strings.Contains(derr.msg, d10Refusal) {
			t.Errorf("%s queues a platform-tier mint away from the hub: %v; want the D10 refusal", who, derr)
		}
		if derr, _ := srv.grantCeilingVr6w(r, platform, nil, false); derr != nil && strings.Contains(derr.msg, d10Refusal) {
			t.Errorf("%s: an action that does not enter the queue refused for D10", who)
		}
		if derr, _ := srv.grantCeilingVr6w(r, iam, nil, true); derr != nil && strings.Contains(derr.msg, d10Refusal) {
			t.Errorf("%s: an IAM-ADMIN proposal refused for D10", who)
		}
		srv.Cfg.Site = d10Hub
		if derr, _ := srv.grantCeilingVr6w(r, platform, nil, true); derr != nil && strings.Contains(derr.msg, d10Refusal) {
			t.Errorf("%s at the hub refused for D10", who)
		}
	}
}
