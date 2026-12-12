# ADR 1334 — A change written by an agent is authored under the agent's own identity and approved by a human code owner

| Field | Value |
|---|---|
| Status | Proposed — designed, not built: the agent App is not created and CodeRabbit is not installed |
| Date | 2026-12-12 |
| Repo scope | Multi: every repository of the organization that takes changes written by agents |
| Amends | [ADR 1015](1015-code-review-discipline.md) (the review tiers: an agent-authored change has four roles), [ADR 1221](1221-outside-contributions-need-a-known-author-or-a-recorded-security-review.md) (its ruleset requires no approving review; an agent-authored change requires one from a human code owner), [ADR 1324](1324-supply-chain-compromise-is-met-in-layers-and-base-images-are-bought-with-an-exit.md) (decision 2: a person reviews every agent-authored change, not only the listed paths) |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1226](1226-every-commit-in-a-pull-request-is-signed-and-verified.md) (every commit in a pull request is signed and verified), [ADR 1246](1246-workflows-pin-actions-and-start-read-only-releases-carry-signatures-and-provenance.md) (workflow permissions and release signatures), [`CONTRIBUTING.md`](../../CONTRIBUTING.md#changes-written-by-agents) ("Changes written by agents") |

## TL;DR (for a layperson)

AI agents write changes to goat for its maintainers. Each such change passes through four hands. The agent writes it under its own account, not the maintainer's. Two automated reviewers read it: CodeQL looks for security flaws, and CodeRabbit, an AI review service, reads it the way a colleague would. Then a human owner approves it, and only that approval lets it merge. Because the agent has its own account, GitHub stops it from approving its own work and lets the maintainer approve it. Code that holds unpublished security fixes is never shown to an outside review service; an in-house reviewer on the organization's own machines reads it instead.

## Context

An agent that writes and pushes a change under a maintainer's account makes that maintainer the pull request's author. GitHub does not let an author approve their own pull request, so the maintainer cannot give the approving review, and a required approval cannot be met without a second person on every change. Author and approver must be different identities for a human approval to be possible at all.

CodeQL code scanning already runs on this repository. An AI review service adds a reader that comments on design and correctness, not only on known flaw patterns. Neither is a person, and neither carries the judgement of an owner who answers for what merges.

Some repositories hold security fixes that are not yet published. Their content must not leave the organization before disclosure.

## Decision

1. **Agents author under their own identity.** The identity is a GitHub App owned by the organization. Its permissions are contents, pull requests, actions and issues write, and checks, statuses and metadata read. It has no workflows and no administration permission, so an agent never writes `.github/workflows/` ([ADR 1324](1324-supply-chain-compromise-is-met-in-layers-and-base-images-are-bought-with-an-exit.md) decision 3); a person carries a workflow change. Its private key is held in the organization's password manager and is never stored on a host. Agents use short-lived installation tokens minted from that key. An agent commits through the GitHub API, so GitHub signs each commit and the commit is verified under ADR 1226, and each commit carries a `Signed-off-by` trailer. Author and approver are different identities: GitHub's self-review protection keeps an agent from approving its own pull request, and lets a human owner approve it.
2. **Four roles act on every agent-authored change.**

   | Role | Who | What it does |
   |---|---|---|
   | Author | the agent, under the App | writes the change, opens the pull request, answers findings |
   | Automated review | CodeQL code scanning | reports security flaws in the change |
   | Automated review | CodeRabbit | reviews the change and comments on it |
   | Approver | a human code owner, a member of the owners team | approves the pull request |

   Only the human approval counts as approval. An automated reviewer comments or requests changes; it never approves. Every CodeQL and CodeRabbit finding is fixed or answered in the pull request before the human reviews it.
3. **CodeRabbit runs on public repositories only.** A repository that holds unpublished security fixes uses an in-house automated review instead. It runs on the organization's own hosts. It also checks that the change still applies cleanly together with every pending fix. The content of such a repository never goes to a third-party service before disclosure.
4. **Release builds that publish keep their second-person approval.** A member of the owners team who did not start the build approves it.

## Alternatives considered

- **Agents push under the maintainer's account.** No human approval is then possible on the maintainer's own work without a second person on every change, and GitHub cannot tell the agent's work from the maintainer's.
- **A machine-user account for agents.** It would present on GitHub as a second person, and it needs a long-lived password or token. An App is plainly automated, has scoped permissions, and issues tokens that expire within the hour.
- **An automated reviewer's approval counts as the approval.** It raises an approval count without a person accountable for the merge.
- **CodeRabbit on every repository.** An outside reviewer reading code that holds an unpublished fix is a disclosure.
- **CodeQL alone as the automated review.** It finds known flaw patterns. It does not comment on whether a change does what it says.

## Consequences

**Positive.** Every agent-authored change names its author truthfully, is read by two automated reviewers, and merges only on a human owner's approval. An agent cannot approve its own work. A leaked installation token expires within the hour and cannot change repository settings or workflows.

**Negative.** Every agent-authored change waits for a human owner. Authors must work through the automated findings before asking for review. A workflow change an agent prepares waits for a person to carry it. The App's private key is one credential that can mint write tokens for every repository it is installed on; it lives only in the password manager. The in-house reviewer for repositories holding unpublished fixes is a service the organization builds and runs.

## Assessor view (SCA-R)

This is a separation-of-duties control on source change. The author is a distinct, non-person identity with least privilege and no administration; approval is reserved to a human code owner. It supports NIST SP 800-53 AC-5 (separation of duties), AC-6 (least privilege), CM-3 and CM-5 (change control and access restrictions for change), SA-11 (developer testing, through code scanning and review) and SC-12 (the App key held in the organization's password manager, tokens short-lived). Keeping unpublished fixes away from third-party services limits who sees a vulnerability before its fix is published. The residual risk is a compromised App key; the compensating controls are the key's custody, token expiry, the absence of administration permission, and the human approval every change needs.

## Trigger conditions for revisit

- GitHub lets an author approve their own pull request, or offers a separate identity for agents acting for a user.
- CodeRabbit changes how it handles or retains repository content.
- An automated reviewer's approval becomes acceptable to the owners team as a merge approval.
- The owners team has too few members to approve agent-authored changes at the rate agents open them.
