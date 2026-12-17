#!/usr/bin/env python3
"""agent-approval: who may approve a pull request the agent App took part in (ADR 1334).

Runs from the base branch (see .github/workflows/agent-approval.yml). It never
checks out, builds or runs the pull request's code: it reads the pull
request, its reviews, its commits, its changed paths and one team's members
from the GitHub API, and the sensitive paths from CODEOWNERS on the base
branch.

The rule applies to a pull request the agent App opened or pushed to. Under
ADR 1334 Amendment 1 a person opens every such pull request and authors every
commit, so the App's part shows only in who pushed. The check finds a push by
the App in three places: the event that started this run (its sender), the
earlier `pull_request_target` runs of agent-approval.yml for the pull request
(their triggering actor), and the `agent-approval-pushed` commit status this
check posts on a head the App pushed. The App holds no statuses permission, so
it can neither post nor remove that status. A pull request the App neither
opened nor pushed to passes. On one it did:

  - an approval at the pull request's head must come from a member of the
    approver team;
  - when the pull request changes a path CODEOWNERS lists, that approving
    member must not be an author or committer of any of its commits.

Configuration, from the deployment of this check, never compiled in:

  AGENT_APP_LOGIN        the App's login, for example `goat-agent[bot]`
  AGENT_APPROVER_TEAM    the approver team's slug in this organization
  AGENT_APPROVAL_TOKEN   a token that holds read:org, to list the team

In the merge queue the workflow sets STATUS_SHA to the queue's commit: the
pull request is decided as on its own head, and the verdict is posted on that
commit, which the queue's required checks report on.

Exit 0: the rule holds, or the App took no part in the pull request. Exit 1: the
rule does not hold; the job summary says what approval is missing. Exit 2:
the check could not decide (missing configuration or an API failure); it
fails closed.
"""
from __future__ import annotations

import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

API = "https://api.github.com"
# GitHub's own committer on web and squash commits is no person.
NOT_A_PERSON = {"web-flow"}
# The commit status posted on a head the App pushed; see the module docstring.
PUSHED_MARKER = "agent-approval-pushed"
WORKFLOW_FILE = "agent-approval.yml"


class ApiError(Exception):
    pass


# ---------------------------------------------------------------- pure logic


def codeowners_patterns(text: str) -> list[str]:
    """The path of each CODEOWNERS line, in order."""
    out = []
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        out.append(line.split()[0])
    return out


def pattern_regex(pattern: str) -> re.Pattern[str]:
    """CODEOWNERS path semantics: a leading `/` anchors at the root, a
    trailing `/` matches everything under a directory, `*` stays in one
    segment, `**` crosses segments, and a pattern with no `/` before its end
    matches in any directory."""
    anchored = pattern.startswith("/")
    p = pattern.lstrip("/")
    if p.endswith("/"):
        p += "**"
    if not anchored and "/" not in p.rstrip("/"):
        p = "**/" + p
    out = []
    i = 0
    while i < len(p):
        if p.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif p.startswith("**", i):
            out.append(".*")
            i += 2
        elif p[i] == "*":
            out.append("[^/]*")
            i += 1
        elif p[i] == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(p[i]))
            i += 1
    return re.compile("^" + "".join(out) + "(?:/.*)?$")


def sensitive(paths: list[str], patterns: list[str]) -> list[str]:
    compiled = [pattern_regex(p) for p in patterns]
    return [p for p in paths if any(rx.match(p) for rx in compiled)]


def approvers_at_head(reviews: list[dict], head: str) -> set[str]:
    """Logins whose latest deciding review is an approval of the head commit.

    A later CHANGES_REQUESTED or DISMISSED review withdraws an approval; a
    COMMENTED review does not. An approval of an earlier commit does not
    count."""
    latest: dict[str, dict] = {}
    for r in reviews:
        state = r.get("state")
        login = (r.get("user") or {}).get("login")
        if not login or state not in {"APPROVED", "CHANGES_REQUESTED", "DISMISSED"}:
            continue
        latest[login] = r  # the API lists reviews oldest first
    return {login for login, r in latest.items()
            if r["state"] == "APPROVED" and r.get("commit_id") == head}


def commit_people(commits: list[dict]) -> set[str]:
    people = set()
    for c in commits:
        for role in ("author", "committer"):
            login = (c.get(role) or {}).get("login")
            if login and login not in NOT_A_PERSON:
                people.add(login)
    return people


def pushers_from_runs(runs: list[dict], number: int) -> set[str]:
    """The accounts that started a `pull_request_target` run of this check for
    pull request `number`: its opener, and each account that pushed to it."""
    out = set()
    for r in runs:
        if not any(p.get("number") == number for p in r.get("pull_requests") or []):
            continue
        login = (r.get("triggering_actor") or r.get("actor") or {}).get("login")
        if login:
            out.add(login)
    return out


def marked_pushed(statuses: list[dict]) -> bool:
    return any(s.get("context") == PUSHED_MARKER for s in statuses)


@dataclass
class Facts:
    pr_author: str
    head: str
    reviews: list[dict]
    commits: list[dict]
    changed: list[str]
    team: set[str]
    app_pushed: bool = False


@dataclass
class Verdict:
    passed: bool
    detail: str
    approvers: list[str] = field(default_factory=list)
    sensitive: list[str] = field(default_factory=list)


def decide(f: Facts, app_login: str, team_slug: str, patterns: list[str]) -> Verdict:
    if f.pr_author != app_login and not f.app_pushed:
        return Verdict(True, f"{app_login} neither opened nor pushed to it; the rule does not apply")
    approved = approvers_at_head(f.reviews, f.head)
    members = sorted(approved & f.team)
    touched = sensitive(f.changed, patterns)
    if not members:
        others = sorted(approved - f.team)
        tail = f" Approvals that do not count: {', '.join(others)}." if others else ""
        return Verdict(False, f"needs an approval at the head {f.head[:12]} from a member of "
                              f"{team_slug}.{tail}", sensitive=touched)
    if touched:
        people = commit_people(f.commits)
        independent = [m for m in members if m not in people]
        if not independent:
            return Verdict(False, f"changes sensitive paths ({', '.join(touched)}): needs an approval "
                                  f"from a member of {team_slug} who is not an author or committer "
                                  f"of its commits; {', '.join(members)} wrote or committed them",
                           approvers=members, sensitive=touched)
        return Verdict(True, f"approved by {', '.join(independent)} of {team_slug}, independent of "
                             f"the commits, on sensitive paths", approvers=independent, sensitive=touched)
    return Verdict(True, f"approved at the head by {', '.join(members)} of {team_slug}", approvers=members)


# ---------------------------------------------------------------- GitHub API


def api(path: str, token: str, key: str = "") -> list | dict:
    """GET every page of an API path. With `key`, the path returns an object
    whose list under `key` is paged; that list is returned."""
    out: list = []
    url = f"{API}{path}{'&' if '?' in path else '?'}per_page=100"
    while url:
        req = urllib.request.Request(url, headers={
            "Authorization": f"Bearer {token}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
        })
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                body = json.loads(resp.read())
                link = resp.headers.get("Link", "")
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as e:
            raise ApiError(f"GET {path}: {e}") from e
        if isinstance(body, dict) and not key:
            return body
        out.extend(body[key] if key else body)
        m = re.search(r'<([^>]+)>;\s*rel="next"', link)
        url = m.group(1) if m else ""
    return out


def read_pr(repo: str, number: str, token: str) -> dict:
    return api(f"/repos/{repo}/pulls/{number}", token)


def app_pushed(repo: str, pr: dict, app: str, token: str) -> bool:
    """Whether the App pushed to the pull request, read from the earlier runs
    of this check and from the marker status on each of its commits."""
    number = pr["number"]
    branch = urllib.parse.quote(pr["head"]["ref"], safe="")
    runs = api(f"/repos/{repo}/actions/workflows/{WORKFLOW_FILE}/runs"
               f"?event=pull_request_target&branch={branch}", token, key="workflow_runs")
    if app in pushers_from_runs(runs, number):
        return True
    for c in api(f"/repos/{repo}/pulls/{number}/commits", token):
        if marked_pushed(api(f"/repos/{repo}/commits/{c['sha']}/statuses", token)):
            return True
    return False


def changed_paths(files: list[dict], expected: int) -> list[str]:
    """Every path the pull request touches, the source of a rename included, so
    moving a path CODEOWNERS lists counts as changing it. GitHub lists at most
    3000 files; a shorter list than the pull request's count is refused."""
    if len(files) != expected:
        raise ApiError(f"the file list has {len(files)} of the pull request's {expected} files")
    out = []
    for f in files:
        out.append(f["filename"])
        if f.get("previous_filename"):
            out.append(f["previous_filename"])
    return out


def gather(repo: str, number: str, org: str, team_slug: str, token: str, team_token: str,
           pr: dict | None = None, pushed: bool = False) -> Facts:
    pr = pr or read_pr(repo, number, token)
    return Facts(
        pr_author=pr["user"]["login"],
        head=pr["head"]["sha"],
        reviews=api(f"/repos/{repo}/pulls/{number}/reviews", token),
        commits=api(f"/repos/{repo}/pulls/{number}/commits", token),
        changed=changed_paths(api(f"/repos/{repo}/pulls/{number}/files", token), pr["changed_files"]),
        team={m["login"] for m in api(f"/orgs/{org}/teams/{urllib.parse.quote(team_slug)}/members", team_token)},
        app_pushed=pushed,
    )


def target(head: str) -> str:
    """The commit the verdict is posted on: the merge queue's commit when the
    workflow names one, otherwise the pull request's head."""
    return os.environ.get("STATUS_SHA") or head


def output(**values: str) -> None:
    """Write step outputs for the workflow, which posts the commit status."""
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a", encoding="utf-8") as fh:
            for k, v in values.items():
                fh.write(f"{k}={v.replace(chr(10), ' ')[:140]}\n")


def summary(text: str) -> None:
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if path:
        with open(path, "a", encoding="utf-8") as fh:
            fh.write(text + "\n")
    print(text)


def main() -> int:
    env = os.environ
    repo = env.get("GITHUB_REPOSITORY", "")
    author = env.get("PR_AUTHOR", "")
    pr = None
    if not author and env.get("PR_NUMBER") and env.get("GITHUB_TOKEN"):
        # A re-evaluation after a review carries no author or head in its
        # event. Read them first, so every verdict below, a configuration
        # error included, is posted on the pull request's head.
        try:
            pr = read_pr(repo, env["PR_NUMBER"], env["GITHUB_TOKEN"])
        except ApiError as e:
            # The workflow has already named the head from its event, so an
            # earlier success on it is replaced by this error.
            summary(f"agent-approval: could not read the pull request: {e}. The check fails closed; re-run it.")
            output(state="error", description="API unreadable; re-run")
            return 2
        author = pr["user"]["login"]
        output(head=target(pr["head"]["sha"]))
    if not env.get("AGENT_APP_LOGIN"):
        summary("agent-approval: not configured; supply the repository variable AGENT_APP_LOGIN. "
                "The check fails closed.")
        output(state="error", description="not configured: AGENT_APP_LOGIN")
        return 2
    app = env["AGENT_APP_LOGIN"]
    pushed = False
    if env.get("PR_SENDER") == app:
        # The App pushed this head: record it where the App cannot remove it.
        pushed = True
        output(marker="1")
    if author != app and not pushed:
        try:
            pr = pr or read_pr(repo, env["PR_NUMBER"], env["GITHUB_TOKEN"])
            pushed = app_pushed(repo, pr, app, env["GITHUB_TOKEN"])
        except (ApiError, KeyError) as e:
            summary(f"agent-approval: could not read who pushed to the pull request: {e}. "
                    "The check fails closed; re-run it.")
            output(state="error", description="API unreadable; re-run")
            return 2
        if not pushed:
            # Decided without the team token, so a pull request from a fork,
            # whose runs get no secrets, is never held.
            summary(f"agent-approval: pass: {app} neither opened nor pushed to it; the rule does not apply")
            output(state="success", description=f"{app} took no part")
            return 0
    missing = [k for k in ("AGENT_APPROVER_TEAM", "AGENT_APPROVAL_TOKEN") if not env.get(k)]
    if missing:
        summary(f"agent-approval: not configured; supply {', '.join(missing)} "
                "(repository variable AGENT_APPROVER_TEAM, secret AGENT_APPROVAL_TOKEN with read:org). "
                "The check fails closed.")
        output(state="error", description="not configured")
        return 2
    org = repo.split("/")[0]
    codeowners = Path(env.get("CODEOWNERS_FILE", "CODEOWNERS"))
    try:
        patterns = codeowners_patterns(codeowners.read_text(encoding="utf-8"))
    except OSError as e:
        summary(f"agent-approval: cannot read {codeowners}: {e}. The check fails closed.")
        output(state="error", description="CODEOWNERS unreadable")
        return 2
    try:
        facts = gather(repo, env["PR_NUMBER"], org, env["AGENT_APPROVER_TEAM"],
                       env["GITHUB_TOKEN"], env["AGENT_APPROVAL_TOKEN"], pr, pushed)
    except (ApiError, KeyError) as e:
        summary(f"agent-approval: could not read the pull request or the team: {e}. "
                "The check fails closed; re-run it.")
        output(state="error", description="API unreadable; re-run")
        return 2
    v = decide(facts, app, env["AGENT_APPROVER_TEAM"], patterns)
    summary(("agent-approval: pass: " if v.passed else "agent-approval: refused: ") + v.detail)
    output(head=target(facts.head), state="success" if v.passed else "failure", description=v.detail)
    return 0 if v.passed else 1


if __name__ == "__main__":
    sys.exit(main())
