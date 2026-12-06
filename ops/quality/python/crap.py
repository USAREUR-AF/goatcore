#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""crap.py: the CRAP score of every Python function in the tree, and the check
that keeps it from growing.

CRAP(fn) = comp^2 * (1 - cov)^3 + comp, where comp is the function's cyclomatic
complexity (radon) and cov the share of its statements that the tests ran
(coverage.py JSON, joined onto the function's line span). A file no test
imports counts as cov = 0.

usage:
  crap.py report --coverage COV.json [--top N] [--json OUT]
  crap.py check  --coverage COV.json --base REF [--whole-tree] [--baseline baseline.json] [--threshold 30]
  crap.py over   --coverage COV.json [--threshold 30]     # the baseline's "crap" map

check refuses (exit 1) when, against REF:
  - a function that is new exceeds the threshold;
  - a function whose lines changed exceeds the threshold and either is not in the
    baseline or scores higher than its baseline entry;
  - a function in the baseline scores higher than its entry: among the changed
    files, or anywhere with --whole-tree (the weekly run, whose coverage is
    every test's).
A function is keyed "path::Qualified.name". Exit 2: cannot read an input.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

from radon.complexity import cc_visit
from radon.visitors import Class

HERE = Path(__file__).resolve().parent
DEFAULT_BASELINE = HERE / "baseline.json"
DEFAULT_THRESHOLD = 30.0
# What counts as code under measurement: tracked Python outside tests, fixtures and vendored trees.
EXCLUDE = re.compile(
    r"(^|/)(tests?|fixtures|vendor|node_modules|testdata)/|(^|/)test_[^/]*\.py$|_test\.py$|(^|/)conftest\.py$|^crates/"
)


def git(*args: str, cwd: Path | None = None) -> str:
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True, text=True).stdout


def measured_files(root: Path) -> list[str]:
    return [p for p in git("ls-files", "*.py", cwd=root).splitlines() if not EXCLUDE.search(p)]


def functions(source: str) -> list[tuple[str, int, int, int]]:
    """(qualified name, first line, last line, complexity) for every function and method."""
    out = []
    for block in cc_visit(source):
        items = block.methods if isinstance(block, Class) else [block]
        for f in items:
            out.append((f.fullname, f.lineno, f.endline, f.complexity))
    return out


def crap(comp: int, cov: float) -> float:
    return round(comp * comp * (1.0 - cov) ** 3 + comp, 1)


def score_tree(root: Path, cov_json: dict) -> tuple[dict[str, dict], list[str]]:
    files = cov_json.get("files", {})
    scores: dict[str, dict] = {}
    unparsed = []
    for path in measured_files(root):
        try:
            fns = functions((root / path).read_text(encoding="utf-8"))
        except (SyntaxError, UnicodeDecodeError, OSError):
            unparsed.append(path)
            continue
        rec = files.get(path)
        executed = set(rec["executed_lines"]) if rec else set()
        missing = set(rec["missing_lines"]) if rec else set()
        for name, first, last, comp in fns:
            span = range(first, last + 1)
            ran = sum(1 for n in span if n in executed)
            total = ran + sum(1 for n in span if n in missing)
            cov = ran / total if total else 0.0
            key = f"{path}::{name}"
            entry = {"complexity": comp, "coverage": round(cov, 3), "crap": crap(comp, cov),
                     "path": path, "first": first, "last": last}
            if key not in scores or entry["crap"] > scores[key]["crap"]:
                scores[key] = entry
    return scores, unparsed


def changed_lines(root: Path, base: str) -> dict[str, set[int]]:
    """New-side line numbers of every hunk in a .py file, merge base to the work tree."""
    diff = git("diff", "-U0", f"{base}...HEAD", "--", "*.py", cwd=root)
    out: dict[str, set[int]] = {}
    path = None
    for line in diff.splitlines():
        if line.startswith("+++ "):
            path = line[6:] if line.startswith("+++ b/") else None
        elif line.startswith("@@") and path:
            m = re.match(r"@@ -\S+ \+(\d+)(?:,(\d+))? @@", line)
            start, count = int(m.group(1)), int(m.group(2) or "1")
            out.setdefault(path, set()).update(range(start, start + max(count, 1)))
    return out


def base_names(root: Path, base: str, path: str) -> set[str]:
    try:
        src = git("show", f"{base}:{path}", cwd=root)
        return {name for name, *_ in functions(src)}
    except (subprocess.CalledProcessError, SyntaxError):
        return set()


def load(path: Path) -> dict:
    try:
        return json.loads(path.read_text())
    except (OSError, json.JSONDecodeError) as e:
        print(f"crap.py: cannot read {path}: {e}", file=sys.stderr)
        sys.exit(2)


def fmt_row(key: str, e: dict) -> str:
    return f"{e['crap']:>8.1f}  {e['complexity']:>4}  {e['coverage'] * 100:>5.1f}%  {key}"


def cmd_report(args, scores, unparsed) -> int:
    ranked = sorted(scores.items(), key=lambda kv: -kv[1]["crap"])
    print(f"{'CRAP':>8}  {'comp':>4}  {'cov':>6}  function")
    for key, e in ranked[: args.top]:
        print(fmt_row(key, e))
    over = sum(1 for _, e in ranked if e["crap"] > args.threshold)
    print(f"\n{len(scores)} functions, {over} over {args.threshold:g}; {len(unparsed)} files radon could not parse")
    if args.json:
        Path(args.json).write_text(json.dumps({"functions": scores, "unparsed": unparsed}, indent=1, sort_keys=True))
    return 0


def cmd_over(args, scores, _unparsed) -> int:
    over = {k: e["crap"] for k, e in sorted(scores.items()) if e["crap"] > args.threshold}
    print(json.dumps(over, indent=1, sort_keys=True))
    return 0


def cmd_check(args, scores, _unparsed) -> int:
    root = Path(args.root)
    listed: dict[str, float] = load(Path(args.baseline)).get("crap", {})
    failures = []
    for path, lines in sorted(changed_lines(root, args.base).items()):
        if EXCLUDE.search(path):
            continue
        before = base_names(root, args.base, path)
        for key, e in scores.items():
            if e["path"] != path or not any(e["first"] <= n <= e["last"] for n in lines):
                continue
            name = key.split("::", 1)[1]
            if e["crap"] <= args.threshold:
                continue
            if name not in before:
                failures.append(f"new function over {args.threshold:g}: {fmt_row(key, e)}")
            elif key not in listed or e["crap"] > listed[key]:
                failures.append(f"changed function over {args.threshold:g}: {fmt_row(key, e)}")
    changed = changed_lines(root, args.base)
    for key, was in sorted(listed.items()):
        now = scores.get(key)
        # coverage from a change's own tests says nothing about other files: judge only theirs
        if not args.whole_tree and (not now or now["path"] not in changed):
            continue
        if now and now["crap"] > was:
            failures.append(f"CRAP rose above its baseline {was:g}: {fmt_row(key, now)}")
    for f in failures:
        print(f)
    if failures:
        print(f"\n{len(failures)} function(s) refused. Add tests that run them, or split them; "
              "a baseline entry only ever goes down.")
        return 1
    print("CRAP check: no new or changed function over the threshold, no baseline entry rose")
    return 0


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("command", choices=["report", "check", "over"])
    ap.add_argument("--coverage", required=True, help="coverage.py JSON report (relative_files = true)")
    ap.add_argument("--root", default=".")
    ap.add_argument("--base", help="git ref to compare against (check)")
    ap.add_argument("--baseline", default=str(DEFAULT_BASELINE))
    ap.add_argument("--threshold", type=float, default=DEFAULT_THRESHOLD)
    ap.add_argument("--top", type=int, default=15)
    ap.add_argument("--whole-tree", action="store_true",
                    help="check: hold every baseline entry, not only those in changed files "
                         "(for a coverage report of every test)")
    ap.add_argument("--json")
    args = ap.parse_args(argv)
    if args.command == "check" and not args.base:
        ap.error("check needs --base")
    scores, unparsed = score_tree(Path(args.root), load(Path(args.coverage)))
    return {"report": cmd_report, "check": cmd_check, "over": cmd_over}[args.command](args, scores, unparsed)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
