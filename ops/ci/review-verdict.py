#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 U.S. Federal Government (in countries where recognized)
# SPDX-License-Identifier: Apache-2.0
"""review-verdict: write a cross-review's verdict as the commit status `review-verdict`.

A reviewer posts it at the end of a review, naming the head they reviewed,
through the workflow (its token writes the status, so a ruleset can require
the status from GitHub Actions alone):

    gh workflow run review-verdict.yml -f pr=<n> -f verdict=PASS -f head=<sha> -f by=<lane>

The workflow runs:

    python3 ops/ci/review-verdict.py write <pr> PASS --head <sha> --by <lane>
    python3 ops/ci/review-verdict.py write <pr> FIX  --head <sha> --by <lane>

which a person with a token that may write commit statuses can also run.

It posts the commit status `review-verdict` on that head: `success` for PASS,
`failure` for FIX. A push makes a new head with no status, so a verdict is
always about the commit it names.

It refuses, and posts nothing, when:
  - the pull request's head is not the head named (the reviewed commit is no
    longer the one that would merge), exit 3;
  - for PASS: any check run or commit status on that head is red or still
    pending, exit 4 (the PASS would vouch for a head that is not green yet).
    Its own earlier `review-verdict` status is not counted.
A FIX is written whatever the checks say.

    python3 ops/ci/review-verdict.py merge-group

is the merge queue's half, run by .github/workflows/review-verdict.yml: it
posts `success` on the queue's commit, because the queue admits only pull
requests whose required statuses, this one included, passed on their head.

--dry-run prints what it would post and posts nothing. The token comes from
GITHUB_TOKEN, else `gh auth token`. Exit 2: usage or an API error.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request

API = "https://api.github.com"
CONTEXT = "review-verdict"
GREEN_CONCLUSIONS = {"success", "neutral", "skipped"}


class ApiError(Exception):
    pass


def token() -> str:
    t = os.environ.get("GITHUB_TOKEN")
    if t:
        return t
    try:
        return subprocess.check_output(["gh", "auth", "token"], text=True).strip()
    except (OSError, subprocess.CalledProcessError) as e:
        raise ApiError(f"no GITHUB_TOKEN and `gh auth token` failed: {e}") from e


def api(path: str, tok: str, method: str = "GET", body: dict | None = None):
    url = path if path.startswith("http") else API + path
    req = urllib.request.Request(url, method=method,
                                 data=json.dumps(body).encode() if body is not None else None,
                                 headers={"Authorization": f"Bearer {tok}",
                                          "Accept": "application/vnd.github+json",
                                          "X-GitHub-Api-Version": "2022-11-28",
                                          "User-Agent": "review-verdict"})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            raw = r.read()
            return json.loads(raw) if raw else None
    except urllib.error.HTTPError as e:
        raise ApiError(f"{method} {url.split('?')[0]}: HTTP {e.code}") from e
    except (urllib.error.URLError, TimeoutError) as e:
        raise ApiError(f"{method} {url.split('?')[0]}: {e}") from e


def pages(path: str, tok: str, key: str, get=None) -> list:
    """Every item of a paginated list endpoint (100 a page)."""
    get = get or api
    out, page = [], 1
    while True:
        sep = "&" if "?" in path else "?"
        body = get(f"{path}{sep}per_page=100&page={page}", tok)
        items = body.get(key, []) if isinstance(body, dict) else (body or [])
        out += items
        if len(items) < 100:
            return out
        page += 1


def not_green(check_runs: list, statuses: list) -> list[str]:
    """Each check run or commit status on the head that is red or not finished.

    A check run is green when completed with success, neutral or skipped. A
    commit status is green when its latest state is success. The newest status
    per context counts (the API lists newest first), and review-verdict's own
    is left out.
    """
    bad = []
    for c in check_runs:
        if c.get("status") != "completed":
            bad.append(f"{c.get('name')}: {c.get('status')}")
        elif c.get("conclusion") not in GREEN_CONCLUSIONS:
            bad.append(f"{c.get('name')}: {c.get('conclusion')}")
    seen = set()
    for s in statuses:
        ctx = s.get("context")
        if ctx in seen or ctx == CONTEXT:
            continue
        seen.add(ctx)
        if s.get("state") != "success":
            bad.append(f"{ctx}: {s.get('state')}")
    return sorted(bad)


def decide(pr_head: str, named_head: str, verdict: str, check_runs: list, statuses: list):
    """(exit code, message) for a write: 0 when the verdict may be posted."""
    if pr_head != named_head:
        return 3, (f"refused: the pull request's head is {pr_head}, not the reviewed head "
                   f"{named_head}; review the new head")
    if verdict == "PASS":
        bad = not_green(check_runs, statuses)
        if bad:
            return 4, ("refused: a PASS needs every check on the head green; not green: "
                       + "; ".join(bad))
    return 0, "ok"


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="cmd", required=True)
    w = sub.add_parser("write", help="post a reviewer's verdict on the reviewed head")
    w.add_argument("pr", type=int)
    w.add_argument("verdict", choices=["PASS", "FIX"])
    w.add_argument("--head", required=True, help="the full sha of the head that was reviewed")
    w.add_argument("--by", required=True, help="the reviewer's lane or name")
    w.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", "USAREUR-AF/goatcore"))
    w.add_argument("--dry-run", action="store_true")
    m = sub.add_parser("merge-group", help="the merge queue's half (the workflow runs it)")
    m.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", "USAREUR-AF/goatcore"))
    m.add_argument("--dry-run", action="store_true")
    a = p.parse_args(argv)

    try:
        tok = token()
        if a.cmd == "merge-group":
            sha = os.environ.get("MERGE_GROUP_SHA", "")
            if len(sha) != 40:
                print("review-verdict: MERGE_GROUP_SHA is not a full commit sha", file=sys.stderr)
                return 2
            body = {"state": "success", "context": CONTEXT,
                    "description": "decided on the pull request's head"}
            if not a.dry_run:
                api(f"/repos/{a.repo}/statuses/{sha}", tok, "POST", body)
            print(f"review-verdict: {sha}: {body['state']} ({body['description']})"
                  f"{' [dry run, nothing posted]' if a.dry_run else ' posted'}")
            return 0

        if not re.fullmatch(r"[0-9a-f]{40}", a.head):
            print("review-verdict: --head must be the full 40-character sha", file=sys.stderr)
            return 2
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,39}", a.by):
            print("review-verdict: --by must be a lane or login: letters, digits, . _ -", file=sys.stderr)
            return 2
        pr = api(f"/repos/{a.repo}/pulls/{a.pr}", tok)
        if pr.get("state") != "open":
            print(f"review-verdict: refused: #{a.pr} is {pr.get('state')}", file=sys.stderr)
            return 3
        runs = pages(f"/repos/{a.repo}/commits/{a.head}/check-runs", tok, "check_runs")
        statuses = pages(f"/repos/{a.repo}/commits/{a.head}/statuses", tok, "")
        code, msg = decide(pr["head"]["sha"], a.head, a.verdict, runs, statuses)
        if code:
            print(f"review-verdict: #{a.pr}: {msg}", file=sys.stderr)
            return code
        state = "success" if a.verdict == "PASS" else "failure"
        body = {"state": state, "context": CONTEXT,
                "description": f"{a.verdict} by {a.by}"[:140]}
        if not a.dry_run:
            api(f"/repos/{a.repo}/statuses/{a.head}", tok, "POST", body)
        print(f"review-verdict: #{a.pr} {a.head}: {state} ({body['description']})"
              f"{' [dry run, nothing posted]' if a.dry_run else ' posted'}")
        return 0
    except ApiError as e:
        print(f"review-verdict: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
