# ADR 1297 — Work is taken by claiming its issue: one assignee, visible, never a lock

| Field | Value |
|---|---|
| Status | Proposed. In use for the goatbuilder 1.0 issues (label `goatbuilder-1.0`) from 5 December 2026; no tool enforces it |
| Date | 2026-12-05 |
| Repo scope | Every goat repository whose work is tracked in GitHub issues, and every person and coding agent working them |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1294](1294-one-holder-changes-a-goatnet-at-a-time.md) (a lock on changing a goatnet, which this decision does not use for work) |

## TL;DR (for a layperson)

When many people and coding agents work through one list of problems at once, two of them pick up the same problem and neither knows until both are done. This decision says how anyone takes a problem: they put their name on its issue and say when they expect to finish. Everyone can see who holds what. Nobody is ever stopped from working: a name on an issue is a claim, not a lock, and a claim that goes quiet can be taken over after asking.

## Context

A release push puts dozens of issues in front of several people and many coding agents at the same time. Without a rule, two workers fix the same issue, or one worker's half-done change collides with another's. A lock (as ADR 1294 uses for changing a running goatnet) would stop that, but a lock on work stops progress whenever its holder goes quiet, and work has no live system to protect. GitHub already shows every issue's assignee, comments and linked pull requests to everyone, with nothing to install.

## Decision

- **D1. One unit of work is one issue.** It lives in the repository that tracks the program, with the program's label. Work too large for one pull request is split into issues before anyone takes it.
- **D2. Taking is assigning yourself and saying so.** The taker assigns themselves and comments `taking: <who>, <expected by>`; a coding agent adds its session name. An issue has one assignee.
- **D3. Check before starting.** An unassigned issue is free. An assigned issue belongs to its holder; anyone may comment, review, test or propose on it, and anyone who wants to work on it asks in the issue first. Two workers who should both work on it split it into two issues.
- **D4. Work is visible early.** Within a working day of taking an issue, the taker opens a draft pull request that says `Fixes <repo>#<n>`.
- **D5. Release.** The pull request merging closes the issue. A taker who stops unassigns themselves with one line saying where the work stands.
- **D6. A quiet claim can be taken over, never silently.** With no activity on the issue or its pull request for 48 hours (4 hours during a release push), anyone may ask in the issue. With no answer for 24 hours (1 hour during a push), they take it with a comment saying so.
- **D7. The same code, one at a time.** When two issues change the same function, the second taker comments `after #<m>` and starts when the first merges, or the two agree a split in the issue.
- **D8. Blocked work is labelled.** An issue waiting on something carries the `blocked` label and one line naming what it waits on.
- **D9. People and agents follow the same rules with the same commands** (`gh issue edit --add-assignee`, `gh issue comment`, `gh pr create --draft`).

## Consequences

- One owner per issue, visible to everyone, with no tracker to keep in step and nothing to install.
- Nothing waits on a holder who has gone quiet beyond the stated time.
- The rules carry over to any later program by changing the label.
- Nothing enforces them. A tool that refuses to start work on an issue assigned to someone else is designed, not built; until it exists the rules hold by agreement, and a collision is found in review.
