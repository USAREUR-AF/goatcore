# goat-id-console

Admin console for the Ory Kratos + Hydra identity plane. One front door
for platform operators to manage identities + groups + invites across
both Kratos instances on nova-a (tenant IdP on port 4434 + operator IdP on
port 4436).

Design: `docs/design/id-admin-console.md`.
ADR: [`docs/adr/0860-id-admin-console-separate-tenant.md`](../../docs/adr/0860-id-admin-console-separate-tenant.md).
Runbook: `docs/operations/id-admin-console-runbook.md`.
Permissions YAML: [`ops/permissions/group-permissions.yml`](../permissions/group-permissions.yml).

## Layout

```
cmd/console/      entry point
internal/
  config/         env loading + IdP map
  kratos/         Kratos admin HTTP client
  hydra/          Hydra admin HTTP client (consent sessions)
  audit/          Audit emitter interface + stderr impl + ring buffer
  store/          Invite token store (in-memory v1)
  permissions/    YAML loader for the permission matrix
  handlers/       HTTP handlers + templates wiring
web/
  templates/      html/template page templates
  static/         CSS + favicon
```

## Build

```
go build ./...
go test ./...
```

Vendored deps: `gopkg.in/yaml.v3` only.

## Run locally (against a real Kratos)

```
LISTEN_ADDR=:8080 \
IDP_TENANT_KRATOS_ADMIN_URL=http://127.0.0.1:4434 \
IDP_TENANT_HYDRA_ADMIN_URL=http://127.0.0.1:4445 \
IDP_OPERATOR_KRATOS_ADMIN_URL=http://127.0.0.1:4436 \
IDP_OPERATOR_HYDRA_ADMIN_URL=http://127.0.0.1:4447 \
PERMISSIONS_YAML_PATH=../permissions/group-permissions.yml \
DEV_BYPASS_AUTH=1 \
go run ./cmd/console
```

`DEV_BYPASS_AUTH=1` short-circuits the `X-Auth-Request-Groups` check for
local development against a Kratos without an oauth2-proxy in front. Never
set this in any deployed environment.

## Status

v1 scaffold: listing (with MFA column + client-side filter) + group editing
+ recovery-link mint + second-factor (2FA) reset + invite-link generation +
permissions render + in-memory audit. Postgres-backed invite + audit store
and Zenoh audit fan-out are TODO behind interfaces.

## Move a peer between mesh groups

1. As a console administrator, open **Users → Access → Peers** on the user's detail
   page and select **Move Group** for the device. Choose a current source
   group and a different destination group. The destination search matches
   group names case-insensitively.
2. Select **Preview Move**. The console uses the `goat admin members move`
   planner to show the proposed mesh membership change or explain a refusal.
   On an enforcing scope, the planner evaluates the candidate declaration
   against warrant’s resolved baseline and shows the effective groups to add
   and remove, including drift the proposal will reconcile, and the previous
   and proposed expiry. A preview leaves membership unchanged.
3. Review the plan and select **Confirm Move**. The console rechecks
   authorization, membership authority, the candidate YAML and its effective
   changes. If any reviewed part changed
   or the five-minute confirmation window expired, review a fresh preview
   before confirming.
   Confirmation uses the console admin and target-tier checks without
   step-up because it prepares a handoff without changing NetBird membership.
   The separate hold-release workflow retains its step-up requirement.
   See [ADR 0860](../../docs/adr/0860-id-admin-console-separate-tenant.md).
4. For a warrant-governed scope, **Declaration ready for review** shows the
   target file and copyable YAML. The proposal binds the peer name to the
   reviewed NetBird ID. Warrant blocks the move if the mapping is ambiguous
   or has changed. In the goatnet configuration repository,
   follow the displayed instruction to replace the existing device entry,
   append a new entry to the existing file, or create the named file. Review
   the current default branch and open a pull request. After approval and
   merge, deploy the declaration through the goatnet's normal process.
   See the [warrant runbook](../../docs/operations/warrant-runbook.md#4a-membership--which-peer-holds-which-group)
   for validation and deployment.

For a report-only or explicitly ungoverned scope, confirmation gives the
administrator a copyable `goat admin members move --apply` command for the
reviewed peer and groups. Run it with an administrator's CLI profile for
the target goatnet. The CLI checks Warrant authority and verifies that the
peer is still in the source group and clear of quarantine and probation
before adding it to the destination. If the console cannot verify the scope, it asks
an administrator to check the membership authority configuration and installed
scope declaration. The console prepares the handoff. Operators open the PR
or run the command, and Ory identity groups are managed separately.

For quarantine and release, use the reviewed
[warrant hold procedure](../../docs/operations/warrant-runbook.md#4a-membership--which-peer-holds-which-group)
on a governed scope. Move Group excludes quarantine, probation and P2P
transitions, including changes produced by the effective warrant plan. Use
the [dormancy reactivation procedure](../../docs/adr/1089-probation-isolation-lifecycle.md)
or the [P2P graduation and revocation procedure](../../docs/operations/p2p-graduation.md)
for those group changes.

Use the dedicated platform-admin, break-glass, or external-service workflow
for changes to `PLATFORM-ADMIN`, `BREAKGLASS`, or `EXTERNAL-INFRA`.

### Reopen a governed move result

Open the peer owner's identity page on the console site that confirmed the
move. Under **Access**, the confirming administrator can find each receipt
or declaration preparation failure by operation ID for seven days. Repeating
the confirmation within five minutes returns the receipt if the plan still
matches. A changed plan or expired proof requires a fresh confirmation.
Preview and confirm a fresh move to prepare copyable YAML. The console saves the
review and its audit record atomically in PostgreSQL, including a failure
to verify the device after confirmation. The audit page can
recover the record after a restart and after the handoff expires. Older
reviews lacking a durable audit record require a fresh preview. Legacy
SQLite exports omit both the review and its audit record. The expiry job
removes receipts after seven days. Site-local audit rows currently have no
automatic expiry or archive. Set the deployment's retention and archive
policy before enabling the feature, keeping audit rows available at least as
long as their receipts.

### Configure the planner

- Set `MOVE_PLANNER_GOAT_BIN` to the absolute path to a compatible `goat`
  executable and `MOVE_PLANNER_PROFILE_DIR` to its absolute console-owned
  profile directory. Supply both paths inside the container for container
  deployments. With Ansible, set `id_admin_console_move_planner_enabled: true`
  and supply `id_admin_console_move_planner_host_bin`
  and `id_admin_console_move_planner_host_profile_dir` to mount the compatible
  binary and dedicated profile read-only. Set
  `id_admin_console_move_planner_sha256` to the digest from the verified
  release. Install the binary in a root-controlled path, owned by root, with
  group and world write access disabled. Leave the Ansible flag off to disable the
  planner. The standard console image supplies the glibc loader and libraries
  for the published Linux `goat` binary through its `runtime-cc` base. Mount
  the release binary for the console's architecture.
- Set `NOTIFY_GOATNET` for the target NetBird instance and
  `MOVE_PLANNER_NB_TOKEN` to a dedicated planner credential from the deployment
  secret store. Keep operator-side references and resolve them at deploy
  time as described in [ADR 1186](../../docs/adr/1186-credentials-at-rest-are-references-only.md).
  Ansible reads `<SITE>_MOVE_PLANNER_NB_TOKEN` through the
  registered `console-move-planner` service identity when the planner is
  enabled. A joining site reads its founder’s token for the shared NetBird
  account. The console keeps Move Group disabled if the token is
  absent or matches `ENROLL_WATCH_NB_TOKEN`. The planner requires
  `MOVE_PLANNER_READ_URL` to point at the HTTPS
  `mgmt-read` route for both console validation and CLI planning. The
  enrollment watcher uses its own credential and `NOTIFY_MGMT_URL`.
  Configure that URL with HTTPS. The Ansible console role derives the planner
  URL from the site
  configuration and requires the split management route when the planner
  is configured. That route enforces read methods. Before enabling the
  planner, verify that its dedicated NetBird credential can read peers,
  groups, policies, and, on enforcing scopes, activity events and setup
  keys. The current service-identity minting tool issues admin-scoped tokens.
  The read endpoint enforces write restrictions for that credential. Rotate
  the planner credential independently of the watcher under the 90-day
  service-token cadence in [ADR 0817](../../docs/adr/0817-credential-hygiene.md).
  The CLI planner
  refuses redirects and does not use HTTP proxies. The console limits planner
  concurrency and captured output. The watcher and
  existing console functions continue to use `NOTIFY_MGMT_URL`.
- For governed confirmation, supply a CLI build that supports
  `--prepare-declaration`. Follow the
  [warrant rollout and rollback checklist](../../docs/operations/warrant-runbook.md#roll-out-console-move-group)
  to verify converger support for `peer_id` before enabling the planner.
  Set `MEMBERSHIP_AUTHORITY=scope` and
  `MEMBERSHIP_SCOPE_PATH` to the absolute path of the reviewed
  `_scope.yaml` with `converge: enforce`. Mount the full scope directory
  read-only so the planner can find existing peer entries and the generated
  baseline across fragments. Set the planner context’s `acl_declaration_dir`
  to a read-only mount of the same ACL taxonomy and matrix used by the
  deployed converger, mounted at `/etc/goat/warrant/acl` by the Ansible role.
  A preview that cannot resolve the required inputs is
  refused.

See the [browser test setup](web/e2e/README.md#move-group) for local
verification against synthetic NetBird data.
