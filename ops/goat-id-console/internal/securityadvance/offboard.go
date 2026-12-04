package securityadvance

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"strings"
)

var organizationPattern = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9-]*$`)

// ErrRepositoryAccessRemains means GitHub confirmed effective access after cleanup.
var ErrRepositoryAccessRemains = errors.New("access remains; an org owner must check direct, team and organization access")

// Offboarder uses a separate organization credential with access to the full
// private repository inventory.
type Offboarder struct {
	org string
	githubClient
}

func NewOffboarder(org, token string, transport http.RoundTripper) *Offboarder {
	return &Offboarder{org: org, githubClient: newGitHubClient(token, transport)}
}

func (o *Offboarder) Org() string { return o.org }

func (c githubClient) json(ctx context.Context, method, path string, status int, dest any) error {
	resp, err := c.request(ctx, method, path, nil)
	if err != nil {
		return err
	}
	return decodeResponse(resp, status, dest)
}

type repoInvitation struct {
	ID      int64   `json:"id"`
	Invitee Account `json:"invitee"`
}

// listRows follows the next-page signal but constructs the URL locally, so a
// Link header cannot redirect the credential.
func listRows[T any](c githubClient, ctx context.Context, path string) ([]T, error) {
	separator := "?"
	if strings.Contains(path, "?") {
		separator = "&"
	}
	var all []T
	for page := 1; ; page++ {
		resp, err := c.request(ctx, http.MethodGet, fmt.Sprintf("%s%sper_page=100&page=%d", path, separator, page), nil)
		if err != nil {
			return nil, err
		}
		next := strings.Contains(resp.Header.Get("Link"), `rel="next"`)
		var rows []T
		if err := decodeResponse(resp, http.StatusOK, &rows); err != nil {
			return nil, err
		}
		if rows == nil {
			return nil, errors.New("GitHub returned no list")
		}
		all = append(all, rows...)
		if !next {
			return all, nil
		}
	}
}

func (o *Offboarder) repos(ctx context.Context) ([]string, error) {
	var org struct {
		Login string `json:"login"`
		Owned *int   `json:"owned_private_repos"`
	}
	path := "/orgs/" + o.org
	if err := o.json(ctx, http.MethodGet, path, http.StatusOK, &org); err != nil {
		return nil, err
	}
	if !strings.EqualFold(org.Login, o.org) || org.Owned == nil || *org.Owned < 0 {
		return nil, errors.New("the cleanup token cannot read the organization's private repository count")
	}
	rows, err := listRows[struct {
		ID         int64  `json:"id"`
		FullName   string `json:"full_name"`
		Visibility string `json:"visibility"`
	}](o.githubClient, ctx, path+"/repos?type=private")
	if err != nil {
		return nil, err
	}
	var private []string
	seen := map[int64]bool{}
	for _, repo := range rows {
		owner, _, _ := strings.Cut(repo.FullName, "/")
		if repo.ID <= 0 || seen[repo.ID] || !strings.EqualFold(owner, o.org) ||
			!repoPattern.MatchString(repo.FullName) || strings.Contains(repo.FullName, "..") {
			return nil, errors.New("GitHub returned an invalid repository inventory")
		}
		seen[repo.ID] = true
		switch repo.Visibility {
		case "private":
			private = append(private, repo.FullName)
		case "internal", "public":
		default:
			return nil, errors.New("GitHub returned an unknown repository visibility")
		}
	}
	if len(private) != *org.Owned {
		return nil, fmt.Errorf("cleanup token sees %d private repositories; GitHub reports %d", len(private), *org.Owned)
	}
	return private, nil
}

func (c githubClient) removeRepoAccess(ctx context.Context, repo string, account Account) error {
	base := "/repos/" + repo
	invitations := base + "/invitations"
	collaborators := base + "/collaborators"
	before, err := listRows[repoInvitation](c, ctx, invitations)
	if err != nil {
		return fmt.Errorf("list invitations: %w", err)
	}
	for _, inv := range before {
		if inv.Invitee.ID == account.ID {
			if inv.ID <= 0 {
				return errors.New("a matching invitation has no ID")
			}
			if err := c.json(ctx, http.MethodDelete, invitations+"/"+strconv.FormatInt(inv.ID, 10), http.StatusNoContent, nil); err != nil {
				return fmt.Errorf("cancel invitation: %w", err)
			}
		}
	}
	direct, err := listRows[Account](c, ctx, collaborators+"?affiliation=direct")
	if err != nil {
		return fmt.Errorf("list direct collaborators: %w", err)
	}
	for _, user := range direct {
		if user.ID != account.ID {
			continue
		}
		// The DELETE takes a login even though the lists and binding use IDs.
		// Resolve it again to catch a changed or reassigned login before writing.
		fresh, err := c.Lookup(ctx, user.Login)
		if err != nil || fresh.ID != account.ID {
			return errors.New("the GitHub login changed during cleanup; retry to verify the current account")
		}
		if err := c.json(ctx, http.MethodDelete, collaborators+"/"+url.PathEscape(fresh.Login), http.StatusNoContent, nil); err != nil {
			return fmt.Errorf("remove direct access: %w", err)
		}
		break
	}

	return c.verifyRepoAccess(ctx, repo, account)
}

func (c githubClient) verifyRepoAccess(ctx context.Context, repo string, account Account) error {
	base := "/repos/" + repo
	after, err := listRows[repoInvitation](c, ctx, base+"/invitations")
	if err != nil {
		return fmt.Errorf("verify invitations: %w", err)
	}
	for _, inv := range after {
		if inv.Invitee.ID <= 0 {
			return errors.New("an invitation has no verifiable GitHub account ID")
		}
		if inv.Invitee.ID == account.ID {
			return errors.New("a matching invitation remains")
		}
	}
	effective, err := listRows[Account](c, ctx, base+"/collaborators?affiliation=all")
	if err != nil {
		return fmt.Errorf("verify effective access: %w", err)
	}
	for _, user := range effective {
		if user.ID <= 0 {
			return errors.New("a collaborator has no verifiable GitHub account ID")
		}
		if user.ID == account.ID {
			return ErrRepositoryAccessRemains
		}
	}
	return nil
}

// Remove checks every private repository. A failed operation is carried in the
// result even if the remaining repositories were checked successfully.
func (o *Offboarder) Remove(ctx context.Context, accountID int64) (int, error) {
	return o.check(ctx, accountID, o.githubClient.removeRepoAccess)
}

// Check reads effective access and pending invitations without changing either.
func (o *Offboarder) Check(ctx context.Context, accountID int64) (int, error) {
	return o.check(ctx, accountID, o.githubClient.verifyRepoAccess)
}

func (o *Offboarder) check(ctx context.Context, accountID int64, verify func(context.Context, string, Account) error) (int, error) {
	if !organizationPattern.MatchString(o.org) || strings.TrimSpace(o.token) == "" {
		return 0, errors.New("X-ADVANCE-001: configure GITHUB_OFFBOARD_ORG and GITHUB_OFFBOARD_TOKEN for private repository cleanup")
	}
	c := o.githubClient
	account, err := c.getAccount(ctx, "/user/"+strconv.FormatInt(accountID, 10))
	if err != nil {
		return 0, fmt.Errorf("resolve the verified GitHub account: %w", err)
	}
	if account.ID != accountID {
		return 0, errors.New("GitHub returned a different account ID")
	}
	repos, err := o.repos(ctx)
	if err != nil {
		return 0, fmt.Errorf("inventory private repositories: %w", err)
	}
	var failures []string
	var accessRemains bool
	checked := 0
	for _, repo := range repos {
		if ctx.Err() != nil {
			failures = append(failures, "GitHub cleanup timed out before verifying every private repository")
			break
		}
		if err := verify(ctx, repo, account); err != nil {
			accessRemains = accessRemains || errors.Is(err, ErrRepositoryAccessRemains)
			failures = append(failures, repo+": "+err.Error())
		} else {
			checked++
		}
	}
	if len(failures) != 0 {
		summary := fmt.Errorf("%d private repositories still need verification: %s", len(repos)-checked, strings.Join(failures[:min(3, len(failures))], "; "))
		if accessRemains {
			return checked, errors.Join(summary, ErrRepositoryAccessRemains)
		}
		return checked, summary
	}
	return checked, nil
}
