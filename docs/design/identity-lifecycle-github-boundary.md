# GitHub access for advance security notices

**Status:** built locally. Deployment verification is separate.

[Decision record](../adr/1291-security-notice-repository-access-requires-an-explicit-admin-action.md) · [Issue 1680](https://github.com/USAREUR-AF/goatcore/issues/1680)

## Implementation plan

1. Retire the generic repository policy, automatic provisioning grants,
   self-service and machine grant routes, and `goat access repo`.
   Keep the public worked examples available through their source links.
2. Show the configured repository in **Private Repo Access** under **Access &
   authorities** on Awaiting Admin. **Add** opens the read invitation form
   for that repository and prefills the optional username from intake.
   The admin can correct or clear the saved username before approval.
   **Preview GitHub account** shows the profile and selects the invitation
   when the lookup succeeds. **Cancel** clears the selection. **Approve &
   provision with read invitation** saves the invitation with the approval.
   For an **Onboarded** or **Enrolled** record, the **Private Repository Access**
   section names the configured GitHub organization. Click the repository name
   to expand the controls on that record. The field prefills from the saved
   intake username or the historical GitHub login on an older record.
   Preview and **Grant read access**
   update the section in place. The section displays the last recorded result.
   It does not poll GitHub for invitation acceptance.
3. Bind the preview to the admin, person, saved username, account and repository for ten
   minutes. The console sends the approved invitation after a successful
   runner result. It locks and rechecks the proposal stage and GitHub account
   ID, then sends a `pull` grant for the configured private repository. It
   records the actor and outcome. GitHub invitation acceptance is separate.
4. Put private repository cleanup on the console departure. The workstation
   finish driver disables GitHub SSH-key lookups and continues to revoke
   recorded and explicitly supplied keys, with host readback.

Routine onboarding and preview perform no GitHub write. Both invitation paths
record the verified account and repository before contacting GitHub. The
invitation worker sends approved invitations after provisioning succeeds. A
failed mint holds the decision for a successful retry. Restoring an archived
record cancels queued delivery and preserves the account binding for cleanup.
A console admin with `IAM-ADMIN` or `PLATFORM-ADMIN` access can approve the
invitation within the existing onboarding approval rules or issue it from an
onboarded record. The console records which admin acted and makes the GitHub
request using the configured grant token.

A GitHub failure leaves onboarding successful and shows
the result on the record for manual review and retry. The repository can change
only through deployment configuration. A queued approval for a different
repository fails for review. Before contacting GitHub, the worker consumes the
queued approval and records an unverified outcome. If result recording fails,
that outcome remains visible. An admin must check GitHub for access or an
invitation and run a new preview and approval before attempting another grant.

## Private repository offboarding

**Status:** built locally. **Offboard** queues GitHub cleanup when an
organization is configured or a grant recorded one. **Mark offboarded** keeps
the GitHub step open for a separate, authorized cleanup. A previously queued
cleanup stays queued. The departure retains its organization across retries
and configuration changes.

1. Reuse the queued departure started by the console. The console checks GitHub
   after the runner reports the goatnet cut outcome. Credential failures or
   GitHub downtime leave cleanup open without delaying the goatnet cut.
2. Resolve the person's verified GitHub account ID. New portal grant records
   contain the ID and approving admin. For accounts added by hand or before
   that record existed, have an administrator verify the account before any
   removal. An absent binding is an unresolved check.
3. Inventory all private repositories in the configured organization, including
   ones that are outside the portal's grant configuration. Page through the
   inventory and pending invitations. Cancel matching repository invitations
   and remove direct grants from the verified account, then check effective
   access again. The removal credential needs coverage of the full private
   inventory. The console compares the enumerated private repos with GitHub's
   organization-owned private repository count before making a write. Keep
   this token separate from the single-repository grant credential.
4. On the departure, click **Verify** and check **Private GitHub repositories**
   under **Planes**. The row shows the last recorded check. If GitHub
   confirms that effective access remains, show **Present**. An organization
   owner can resolve access through a team or the organization. Missing
   credentials and incomplete checks show **Unknown**. Either result keeps
   the departure open when recorded by the cleanup worker. Use the row's
   **GitHub cleanup** link to retry or confirm the account for an older or
   manually granted departure.
   The last recorded absence has a timestamp. Click **Recheck GitHub access**
   to read current access and invitations without changing the saved receipt.
   For a previously verified departure, **Recheck and retry GitHub cleanup if
   needed** reads current access again and queues an audited retry if the new
   result is **Present** or **Unknown**. The overall Verify verdict requires a
   current GitHub check.

The console checks the departing account IDs against active portal bindings
before removing access, including bindings under a different email. In a
multi-site goatnet GitHub writes run at the hub against one database. Advance
notice grants are available for hub-owned records. GitHub cleanup queued at
another site waits for the departure to replicate to the hub.

Test with multiple repositories, paginated results, hand-granted access,
pending invitations, inherited access and failed reads. A departure can report
the GitHub step complete only after it verifies access is absent across the
full private inventory.

## Compatibility

The approved invitation is stored privately with the proposal. The grant
appends its outcome to the existing `repo_grants` column. The old
entries and `repo_overrides` are preserved and both columns stay out of proposal
API responses. A departure stores its GitHub result and any additional
admin-verified account ID separately. Manifests keep accepting optional `identity.github` metadata
because rejecting the historical field would invalidate existing records.
New intake usernames are stored in `identity.github_username_hint` and only
prefill the optional security-notice account preview. The standalone SSH-key lookup,
public source and release links, and private reporting retain their own uses.

## Deployment

- Configure `id_admin_console_security_advance_repo` and
  `id_admin_console_security_advance_token` in the deployment overlay. The
  console reads `SECURITY_ADVANCE_REPO` and `GITHUB_SECURITY_ADVANCE_TOKEN`.
  Both values empty disables the action. The repository must belong to the
  configured cleanup organization. Invitations are paused when the cleanup
  token is absent. The grant credential needs Administration
  write on the one selected repository for collaborator invitations. Recipients
  receive read access. See [GitHub's collaborator API](https://docs.github.com/en/rest/collaborators/collaborators#add-a-repository-collaborator).
  Have the GitHub organization owner supply the restricted token. When using
  1Password, store the token there and resolve the secret reference during
  deployment using the [credential handling process](../adr/1186-credentials-at-rest-are-references-only.md).
- Remove retired GitHub repository cleanup declarations. Deployments can
  continue to declare infrastructure-code accounts using `iac-map` and
  `match: declared`.
- Configure `id_admin_console_github_offboard_org` and
  `id_admin_console_github_offboard_token` in the deployment overlay. The
  console reads `GITHUB_OFFBOARD_ORG` and `GITHUB_OFFBOARD_TOKEN`. Use a
  dedicated fine-grained token owned by an organization owner, with all
  repositories selected and repository Administration write. Verify the
  deployed token can read the organization's `owned_private_repos` count
  and enumerate the full inventory before rollout. The Ansible role rejects
  a redeploy that drops an existing cleanup organization. Set
  `id_admin_console_allow_github_offboard_clear` only for intentional retirement.
- Deploy the console image and role. Update the CLI and the checkout used by
  offboarding operators. Verify ordinary onboarding and an explicit grant on
  the enabled deployment, including invitation acceptance. Exercise a console
  departure and verify that both the repository invitation and effective access
  are absent. Rotate a test credential and verify that a rejected token leaves
  the cleanup open and retryable.
- After verifying the replacement console, revoke the token previously supplied
  as `GITHUB_ONBOARD_TOKEN`. Remove that secret and the old repository policy
  from the deployment configuration.

## Verification

The console tests use PostgreSQL and a mock GitHub transport. They cover normal
onboarding with zero GitHub calls, approval with an explicitly selected
invitation, a failed mint, retroactive grants, admin permissions, confirmation
tampering, changed accounts, existing access, invitation and failure
results, and preserved history. Validate the console with
`TEST_PG_DSN=<local test DSN> go test -race -count=1 ./...` from
`ops/goat-id-console`, along with Go vet and its pinned linter. The browser
preview uses simulated GitHub responses to exercise the inline panel.

The private repository cleanup tests passed with multiple pages, a direct
grant outside the notice repository, a pending invitation, inherited access,
incomplete token coverage, token rejection, and service failure. The console
tests verified that a failed cleanup leaves the departure open after the goatnet
cut and that a GitHub-only retry can close it. Checkpoint migration tests passed
with the new fields absent from a legacy file. Go vet, pinned lint, and Ansible
syntax checks also passed.

The earlier CLI workspace tests on Rust 1.100.0 passed 3,245 tests with one
ignored. The driver and adapter suites passed 106 tests. The Rust formatter
reported preexisting drift on unchanged files. No running deployment or live
GitHub invitation has been exercised.
