#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""ci-minutes.py: GitHub Actions runner-minutes spent per merged pull request.

For a sample of pull requests merged in a date window it adds up the
duration of every job GitHub Actions ran for that pull request, on each
trigger:

  pull_request   every head commit the pull request had (runs listed by its
                 branch, so force-pushed heads count too)
  merge_group    the merge queue's run of the commit that landed
  push           the push to main of that same commit (the queue's commit
                 and the commit on main are one SHA)
  schedule       the window's scheduled runs, divided by the number of pull
                 requests merged in the window

A job's minutes are its check run's completed_at minus started_at, unrounded.
A job cancelled before it started counts zero. Merge-queue runs of groups that
failed and were rebuilt under another SHA are not found, so merge_group is a
lower bound.

Usage:
  ci-minutes.py --since 2026-11-23 --until 2026-12-06 --sample 40 \\
      --cache /tmp/ci-minutes-cache > baseline.md
  ci-minutes.py --pr 2556 --pr 2561 --cache /tmp/ci-minutes-cache

--pr measures the named pull requests instead of a sample (open ones have
only pull_request runs). Every API answer is cached under --cache, so a
second run with the same arguments makes no API calls. Needs `gh` signed in.
"""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import statistics
import subprocess
import sys
from collections import defaultdict

REPO = "USAREUR-AF/goatcore"
TRIGGERS = ["pull_request", "merge_group", "push", "schedule"]


class Api:
    def __init__(self, cache: str, repo: str):
        self.cache = cache
        self.repo = repo
        self.calls = 0
        os.makedirs(cache, exist_ok=True)

    def get(self, path: str, paginate: bool = True):
        key = hashlib.sha256(path.encode()).hexdigest()[:24]
        f = os.path.join(self.cache, key + ".json")
        if os.path.exists(f):
            with open(f) as fh:
                return json.load(fh)
        cmd = ["gh", "api", path]
        if paginate:
            cmd += ["--paginate", "--slurp"]
        out = subprocess.run(cmd, capture_output=True, text=True)
        self.calls += 1
        if out.returncode != 0:
            raise RuntimeError(f"gh api {path}: {out.stderr.strip()}")
        data = json.loads(out.stdout)
        with open(f, "w") as fh:
            json.dump(data, fh)
        return data

    def pr_list(self, since: dt.date, until: dt.date):
        prs = []
        day = since
        while day <= until:
            key = f"prs-{self.repo.replace('/', '_')}-{day}"
            f = os.path.join(self.cache, key + ".json")
            if os.path.exists(f):
                with open(f) as fh:
                    page = json.load(fh)
            else:
                out = subprocess.run(
                    ["gh", "pr", "list", "-R", self.repo, "--state", "merged",
                     "--search", f"merged:{day}", "--limit", "1000",
                     "--json", "number,headRefName,mergeCommit,mergedAt"],
                    capture_output=True, text=True)
                self.calls += 1
                if out.returncode != 0:
                    raise RuntimeError(out.stderr.strip())
                page = json.loads(out.stdout)
                with open(f, "w") as fh:
                    json.dump(page, fh)
            prs += page
            day += dt.timedelta(days=1)
        return sorted(prs, key=lambda p: p["mergedAt"])

    def runs(self, query: str):
        pages = self.get(f"repos/{self.repo}/actions/runs?per_page=100&{query}")
        return [r for p in pages for r in p["workflow_runs"]]

    def check_runs(self, sha: str):
        pages = self.get(f"repos/{self.repo}/commits/{sha}/check-runs?per_page=100&filter=all")
        return [c for p in pages for c in p["check_runs"]]

    def jobs(self, run_id: int):
        pages = self.get(f"repos/{self.repo}/actions/runs/{run_id}/jobs?per_page=100&filter=all")
        return [j for p in pages for j in p["jobs"]]


def minutes(started, completed) -> float:
    if not started or not completed:
        return 0.0
    a = dt.datetime.fromisoformat(started.replace("Z", "+00:00"))
    b = dt.datetime.fromisoformat(completed.replace("Z", "+00:00"))
    return max(0.0, (b - a).total_seconds() / 60.0)


def workflow_name(run) -> str:
    return os.path.basename(run.get("path", "")).split("@")[0] or run["name"]


def evenly(items: list, k: int) -> list:
    """k items spread evenly over the whole list: item i is the middle of the
    i-th of k equal slices, so the first slice and the last are both sampled
    (all of the list when k is not smaller than it)."""
    n = len(items)
    return [items[(2 * i + 1) * n // (2 * k)] for i in range(min(k, n))] if k < n else list(items)


def pr_rows(api: Api, pr: dict):
    """Yield (trigger, workflow, job, minutes) for one pull request."""
    suites = {}
    shas = set()
    for r in api.runs(f"branch={pr['headRefName']}&event=pull_request"):
        nums = [x["number"] for x in r.get("pull_requests") or []]
        if nums and pr["number"] not in nums:
            continue  # the branch name was used by another pull request
        if pr.get("mergedAt") and r["created_at"] > pr["mergedAt"]:
            continue
        suites[r["check_suite_id"]] = r
        shas.add(r["head_sha"])
    merge = (pr.get("mergeCommit") or {}).get("oid")
    if merge:
        for r in api.runs(f"head_sha={merge}"):
            if r["event"] in ("merge_group", "push"):
                suites[r["check_suite_id"]] = r
        shas.add(merge)
    for sha in sorted(shas):
        for c in api.check_runs(sha):
            if (c.get("app") or {}).get("slug") != "github-actions":
                continue
            run = suites.get((c.get("check_suite") or {}).get("id"))
            if run is None or run["event"] not in TRIGGERS:
                continue
            yield run["event"], workflow_name(run), c["name"], minutes(c["started_at"], c["completed_at"])


def schedule_rows(api: Api, since: dt.date, until: dt.date):
    for r in api.runs(f"event=schedule&created={since}..{until}"):
        for j in api.jobs(r["id"]):
            yield "schedule", workflow_name(r), j["name"], minutes(j["started_at"], j["completed_at"])


def table(rows, head):
    out = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    out += ["| " + " | ".join(str(x) for x in r) + " |" for r in rows]
    return "\n".join(out)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--since", type=dt.date.fromisoformat)
    ap.add_argument("--until", type=dt.date.fromisoformat)
    ap.add_argument("--sample", type=int, default=40)
    ap.add_argument("--pr", type=int, action="append", default=[])
    ap.add_argument("--cache", required=True)
    ap.add_argument("--repo", default=REPO)
    ap.add_argument("--top-jobs", type=int, default=30)
    a = ap.parse_args()
    api = Api(a.cache, a.repo)

    if a.pr:
        prs = []
        for n in a.pr:
            p = api.get(f"repos/{a.repo}/pulls/{n}", paginate=False)
            prs.append({"number": n, "headRefName": p["head"]["ref"], "mergedAt": p.get("merged_at"),
                        "mergeCommit": {"oid": p["merge_commit_sha"]} if p.get("merged_at") else None})
        merged_count = None
    else:
        if not (a.since and a.until):
            ap.error("--since and --until, or --pr")
        allprs = api.pr_list(a.since, a.until)
        merged_count = len(allprs)
        prs = evenly(allprs, a.sample)

    per_pr = []                       # (number, {trigger: minutes})
    by_wf = defaultdict(float)        # (trigger, workflow) -> minutes over sample
    by_job = defaultdict(float)       # (workflow, job) -> minutes over sample
    by_job_trig = defaultdict(lambda: defaultdict(float))
    for pr in prs:
        t = defaultdict(float)
        for trig, wf, job, m in pr_rows(api, pr):
            t[trig] += m
            by_wf[(trig, wf)] += m
            by_job[(wf, job)] += m
            by_job_trig[(wf, job)][trig] += m
        per_pr.append((pr["number"], t))

    n = len(per_pr)
    sched_total = 0.0
    sched_wf = defaultdict(float)
    if merged_count:
        for _, wf, job, m in schedule_rows(api, a.since, a.until):
            sched_total += m
            sched_wf[wf] += m
    sched_per_pr = sched_total / merged_count if merged_count else 0.0

    def tot(t):
        return sum(t.get(k, 0.0) for k in TRIGGERS[:3]) + sched_per_pr

    totals = [tot(t) for _, t in per_pr]
    print(f"# CI runner-minutes per merged pull request\n")
    if merged_count:
        print(f"Window {a.since} to {a.until}: {merged_count} pull requests merged, "
              f"{n} sampled evenly by merge time. Repository {a.repo}.\n")
    else:
        print(f"Pull requests: {', '.join('#%d' % p for p, _ in per_pr)}. Repository {a.repo}.\n")
    print("## Per trigger, minutes per pull request\n")
    rows = []
    for k in TRIGGERS:
        if k == "schedule":
            vals = [sched_per_pr] * n
        else:
            vals = [t.get(k, 0.0) for _, t in per_pr]
        if n:
            rows.append((k, f"{statistics.median(vals):.0f}", f"{statistics.mean(vals):.0f}"))
    if n:
        rows.append(("**total**", f"**{statistics.median(totals):.0f}**", f"**{statistics.mean(totals):.0f}**"))
    print(table(rows, ["Trigger", "Median", "Mean"]))
    print()
    if merged_count:
        print(f"Schedule: {sched_total:.0f} minutes in the window over {merged_count} merged pull requests.\n")

    print("## Per workflow, mean minutes per pull request\n")
    wfs = defaultdict(lambda: defaultdict(float))
    for (trig, wf), m in by_wf.items():
        wfs[wf][trig] += m / n
    for wf, m in sched_wf.items():
        wfs[wf]["schedule"] += m / merged_count
    rows = []
    for wf, t in sorted(wfs.items(), key=lambda kv: -sum(kv[1].values())):
        s = sum(t.values())
        if s < 0.5:
            continue
        rows.append((f"`{wf}`", *(f"{t.get(k, 0.0):.1f}" for k in TRIGGERS), f"{s:.1f}"))
    print(table(rows, ["Workflow", *TRIGGERS, "Total"]))
    print()

    print(f"## Top {a.top_jobs} jobs, mean minutes per pull request (schedule excluded)\n")
    rows = []
    for (wf, job), m in sorted(by_job.items(), key=lambda kv: -kv[1])[: a.top_jobs]:
        t = by_job_trig[(wf, job)]
        rows.append((f"`{wf}`", job, *(f"{t.get(k, 0.0) / n:.1f}" for k in TRIGGERS[:3]), f"{m / n:.1f}"))
    print(table(rows, ["Workflow", "Job", *TRIGGERS[:3], "Total"]))
    print()

    print("## Per pull request\n")
    rows = [(f"#{p}", *(f"{t.get(k, 0.0):.0f}" for k in TRIGGERS[:3]), f"{tot(t):.0f}") for p, t in per_pr]
    print(table(rows, ["PR", *TRIGGERS[:3], "Total incl. schedule share"]))
    print(f"\nAPI calls made by this run: {api.calls}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
