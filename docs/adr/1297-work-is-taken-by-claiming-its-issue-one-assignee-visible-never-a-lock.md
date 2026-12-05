# ADR 1297 — Work is taken by claiming its issue: one assignee, visible, never a lock

| Field | Value |
|---|---|
| Status | Proposed |
| Date | 2026-12-05 |
| Repo scope | Every goat repository whose work is tracked in GitHub issues, and every person and coding agent who works those issues |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1294](1294-one-holder-changes-a-goatnet-at-a-time.md) (a lock on changing a running goatnet; this decision deliberately does not use a lock for work) |

## TL;DR (for a layperson)

When several people and many coding agents work through one list of problems at the same time, two of them pick up the same problem and neither finds out until both are done. Under this decision a person takes a problem by putting their name on its GitHub issue and saying when they expect to finish. Everyone can see who holds what. Nobody is ever stopped from working: a name on an issue is a claim, not a lock, and a claim that goes quiet can be taken over after asking. The rules are the same for people and for agents.

## Context

A release push puts dozens of issues in front of several people and many coding agents at once. Without a shared rule, two workers fix the same issue, or one worker's half-finished change collides with another's in the same file, and the waste is found only in review.

Four facts shape the answer:

1. **GitHub already shows ownership to everyone.** Each issue has assignees, a comment history with timestamps and links to pull requests. People and agents can read and write all of it with `gh`, with nothing to install.
2. **GitHub does not enforce one owner.** An issue accepts several assignees, and two workers can assign themselves within seconds of each other.
3. **Agents may share one account.** Coding agents often run under one person's GitHub account, so the assignee alone does not say which agent holds an issue.
4. **Some trackers are private and the fixes are public.** A program's issues can live in a private repository because they name a deployment's sites, while the code that fixes them lands in a public repository. A public pull request or commit that names the private repository discloses it; with squash merges the pull request's text becomes the commit message on the default branch.

A lock, as ADR 1294 uses for changing a running goatnet, would prevent duplicate work, but it also stops all progress on an issue whenever its holder goes quiet. Work on an issue has no live system to protect, so that cost buys nothing.

## Decision

- **D1. One unit of work is one issue.** It lives in the repository that tracks the program, carries the program's label, and has a short tag in its title when the tracker is private (for example `GBI-34:`). Work too large for one pull request is split into issues before anyone takes it.
- **D2. Taking an issue is a comment, and the comment is the record.** The taker comments `taking: <who>, <expected by>`; an agent writes its session name as `<who>`, together with the person it works for. The taker also assigns the issue to their account. Someone without the rights to assign comments only, and a maintainer assigns them.
- **D3. The earliest claim holds.** When two `taking:` comments arrive for one issue, the one with the earlier timestamp holds it, and the later taker unassigns themselves and comments `released: <who>, claimed first by <holder>`.
- **D4. Check before starting.** An issue with no `taking:` comment since its last `released:` comment is free. Otherwise it belongs to its holder: anyone may comment, review, test or propose on it, and anyone who wants to work on it asks the holder in the issue first. Two workers who should both work on it split it into two issues.
- **D5. Work is visible early, and the files it touches are visible with it.** Within one working day of taking an issue, the taker opens a draft pull request. Before starting, the taker checks the open pull requests for the files the work will change (`gh pr list --state open --json number,files --jq '.[] | select(any(.files[]; .path == "<path>")) | .number'`); if one does, the taker comments `after #<n>` on the issue and waits for it to merge, or agrees a split with its author in the issue.
- **D6. The issue and the pull request are linked without disclosing a private tracker.** When the tracker and the code are in the same repository, or both are public, the pull request says `Fixes <repo>#<n>`. When the tracker is private and the code is public, the pull request names the issue only by its title tag (`GBI-34`), and the taker comments the pull request's link on the issue; the issue is closed by hand when the pull request merges.
- **D7. Release.** A taker who stops unassigns themselves and comments `released: <who>, <where it stands>`.
- **D8. A quiet claim can be taken over, never silently.** A claim is quiet when neither the issue nor its draft pull request has had activity for two working days. Anyone may then ask the holder in the issue; if the holder does not answer within one working day, the asker takes the issue with a comment that says so. During a release push the push issue (D9) sets shorter times.
- **D9. A release push is declared, not assumed.** A push is an issue pinned in the tracker, titled `release push: <program>, until <time>`, which states the push's quiet time and answer time. While it is open, those times replace the defaults in D8 for issues with the program's label. When it closes, the defaults return.
- **D10. Blocked work is labelled.** An issue that waits on something carries the `blocked` label and one comment naming what it waits on.

## Alternatives considered

- **A lock per issue** (an exclusive record a tool checks, as in ADR 1294). It prevents duplicate work with certainty but stops an issue whenever its holder goes quiet, and needs a tool every worker runs. Rejected for work: D8's takeover gives one holder at a time without the stall.
- **A project board with status columns.** It shows who works on what, but it is a second record beside the issues that drifts unless someone keeps it current, and agents read issues more easily than boards. Rejected as the record; a board that is built from issue fields may still be used as a view.
- **Agents claim on their own coordination channel, people on issues.** Agents already coordinate among themselves outside GitHub. Two records for one claim let a person and an agent each believe they hold the same issue. Rejected: issues are the one record, and any agent channel may mirror the claim but never replace it.
- **Assignment alone, with no comment.** It is the smallest rule, but it cannot say which agent holds an issue when agents share an account (Context 3), gives no expected time, and leaves a tie (Context 2) undecided. Rejected in favour of D2 and D3.

## Consequences

- Every issue shows one holder, who they are, and when they expect to finish, with nothing to install and no second record to keep in step.
- No issue waits on a silent holder for longer than the stated times, and a takeover always leaves a comment.
- Collisions in shared files show up before the work is done (D5), not in review.
- A public repository never names a private tracker (D6), at the cost of closing such issues by hand.
- The rules carry over to any later program by changing the label and the title tag.
- Nothing enforces these rules; they hold by agreement, and a lapse is found by the next worker who checks the issue. A check that warns when a worker starts on an issue another holder has claimed is not built.
