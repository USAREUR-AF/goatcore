# Recovery code approval: a second person before a re-bind code is released

| Field | Value |
|---|---|
| Status | **Designed, not built.** It uses the record of every mint, `recovery_code_mints` (`ops/goat-id-console/internal/onboardstore/recovery_mints.go`, inventory C48) |
| Decides | how goat-id-console applies ADR 1319 decision 11's second approval |
| Companions | [`phoenix-import.md`](phoenix-import.md) (§4 tiers, §7 approvals), [`island-mode-write-inventory.md`](island-mode-write-inventory.md) (§4.3a) |

## 1. What it is for

**Plain.** A recovery code signs a person into their account without a passkey, so whoever holds one
holds the account. A person's first code, for an account that has never been used, needs only their
sponsor. A code for an account that has been used, or for an administrator, needs a second person to
approve it before anyone sees it.

**Detail.** ADR 1319 decision 11: "A first enrolment needs only the sponsor. A re-bind (any identity
that has signed in before), and any code for a privileged subject (the privileged tier of
`phoenix-import.md` §4), is released only after a second person approves the mint: an identity
administrator for a routine re-bind, a person on `goatnet_rebuild_approvers` for a privileged subject;
never the minter or the subject."

## 2. Which mints need an approval

The console reads the subject from Kratos (`GET /admin/identities/{id}?include_credential=…`) before it
mints:

| Subject | Read as | Approval |
|---|---|---|
| First enrolment | the identity holds no credential of any type (password, WebAuthn, TOTP, lookup secret). Setting a credential needs a session, so an identity with none has never signed in | none: the sponsor's mint is released at once, as today |
| Routine re-bind | the identity holds at least one credential, and is not privileged | an identity administrator (`IAM-ADMIN` or `PLATFORM-ADMIN`) |
| Privileged | the identity's groups hold `PLATFORM-ADMIN` or `IAM-ADMIN` (`phoenix-import.md` §4, first row) | a person on `goatnet_rebuild_approvers` |

A subject the console cannot read (Kratos does not answer, or the groups or credentials are missing from
the answer) is privileged: the console never lowers the rule for lack of data. The three paths that mint
right after creating the identity (an administrator's create, an invite's accept, the onboarding
welcome package) read the subject too; a new identity holds no credential, so they stay as they are.

## 3. Request, approval, release

**Plain.** The administrator who asks for a re-bind code gets a request, not a code. A second person
approves the request. Then the administrator who asked mints the code and hands it over.

**Detail.**

1. **Request.** `POST /users/{id}/recovery-link` on a subject that needs an approval writes a row of
   `recovery_mint_requests` (random id, subject, requester, reason, whether the subject is privileged,
   requested time, an expiry 24 hours later, site) and mints nothing. The request is shown on a queue
   page beside the operator-key requests.
2. **Approval.** `POST /recovery-requests/{id}/approve`, behind step-up, writes a row of
   `recovery_mint_approvals` (request id, approver, time, site). The store answers whether this person may
   approve, in one function that the page and the route both call, as
   `OperatorKeyDecisionCheck` does for operator keys (`internal/onboardstore/operatorkeys.go`): the approver
   is neither the requester nor the subject, compared after case, plus-address and lookalike folding
   (`selfcheck.Same`); an approver who cannot be told apart from either is refused. For a routine subject
   the approver holds `IAM-ADMIN` or `PLATFORM-ADMIN`; for a privileged subject the approver's handle is on
   `goatnet_rebuild_approvers`, which the console reads from the goatnet's configuration
   (`GOATNET_REBUILD_APPROVERS`, set by its role from the goatnet's `goatnet_rebuild_approvers`). With that
   unset, every privileged approval is refused, with a message naming the variable.
3. **Release.** `POST /recovery-requests/{id}/mint`, by the requester only, on a request that is approved
   and not expired, mints the code through `mintRecoveryRecorded` with the approver in the record, writes a
   row of `recovery_mint_request_uses` (request id, site) and shows the code once. A request is used once:
   a second mint at the same site is refused.

All three tables are insert-only, made by every `Open` of the onboarding store and replicated with its
other tables. Two sites cut off from each other can each approve or use the same request; the
approvals and uses have the key (request id, site), as `admin_invite_uses` does, so both rows replicate
and a request used at two sites is a resolution-queue entry (`value_collisions`), with both mints in
`recovery_code_mints`.

## 4. The eviction re-bind

The import's re-bind of a released person (ADR 1319 decisions 4 and 7) is a request of §3 with the
reason `eviction re-bind`, written only after the out-of-band check is recorded. The approval and the
release follow §3. A privileged person's check and approval are by two different people on
`goatnet_rebuild_approvers`, neither of them the person.

## 5. Order of work

| Step | What | Status |
|---|---|---|
| 1 | The subject read and the three cases of §2 | designed, not built |
| 2 | `recovery_mint_requests`, `recovery_mint_approvals`, `recovery_mint_request_uses`, the decision check and the three routes of §3 | designed, not built |
| 3 | `GOATNET_REBUILD_APPROVERS` in the console's role and configuration | designed, not built |
| 4 | The queue page | designed, not built |
| 5 | The import's request for a released person (§4) | designed, not built |
