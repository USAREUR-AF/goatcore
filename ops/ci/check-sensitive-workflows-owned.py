#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""check-sensitive-workflows-owned: every workflow that can reach a secret, publish or sign is named in CODEOWNERS.

ADR 1324 decision 2. A person reviews only the changes that can reach a secret, publishing or signing.
CODEOWNERS matches paths, not contents, so it names each such workflow file. This check keeps that list
complete: it fails when a workflow under .github/workflows/ does any of the following and has no line of
its own in CODEOWNERS:

  - runs a job in an environment (`environment:`)
  - asks for `packages: write`, `id-token: write`, `contents: write` or `attestations: write`
  - reads a secret other than GITHUB_TOKEN (`${{ secrets.NAME }}`)
  - runs on `pull_request_target` or `workflow_run` (base-repository token and secrets)
  - creates, uploads or edits a release, attests, or signs with cosign

A new workflow that gains one of these, or an existing one that does, therefore fails until CODEOWNERS
names it, and the CODEOWNERS change itself needs a code owner's review. It also fails on a CODEOWNERS
line for a workflow file that does not exist, so the list does not drift.

Usage:
  check-sensitive-workflows-owned.py [--repo DIR]
  check-sensitive-workflows-owned.py --self-test
"""
from __future__ import annotations

import argparse
import re
import sys
import tempfile
from pathlib import Path

REASONS = [
    ("environment", r"^\s+environment:\s*\S"),
    ("packages: write", r"packages:\s*write"),
    ("id-token: write", r"id-token:\s*write"),
    ("contents: write", r"contents:\s*write"),
    ("attestations: write", r"attestations:\s*write"),
    ("a secret", r"\$\{\{\s*secrets\.(?!GITHUB_TOKEN\b)[A-Za-z_]"),
    ("pull_request_target", r"^\s*pull_request_target:"),
    ("workflow_run", r"^\s*workflow_run:"),
    ("a release", r"gh release (create|upload|edit)|action-gh-release"),
    ("an attestation", r"actions/attest|attest-image"),
    ("a signature", r"cosign (sign|attest)"),
]


def sensitive(text: str) -> list[str]:
    return [name for name, rx in REASONS if re.search(rx, text, re.M)]


def owned_paths(codeowners: str) -> set[str]:
    out = set()
    for line in codeowners.splitlines():
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) >= 2 and parts[0].startswith("/.github/workflows/"):
            out.add(parts[0].lstrip("/"))
    return out


def check(repo: Path) -> list[str]:
    co = repo / "CODEOWNERS"
    owned = owned_paths(co.read_text()) if co.exists() else set()
    problems = []
    wf = sorted((repo / ".github/workflows").glob("*.y*ml"))
    for p in wf:
        rel = p.relative_to(repo).as_posix()
        why = sensitive(p.read_text(errors="replace"))
        if why and rel not in owned:
            problems.append(f"{rel}: uses {', '.join(why)}; add `/{rel} @USAREUR-AF/goat-owners` to CODEOWNERS")
    present = {p.relative_to(repo).as_posix() for p in wf}
    for rel in sorted(owned - present):
        problems.append(f"CODEOWNERS names /{rel}, which does not exist; remove the line")
    return problems


def self_test() -> int:
    with tempfile.TemporaryDirectory() as td:
        t = Path(td)
        (t / ".github/workflows").mkdir(parents=True)
        (t / ".github/workflows/plain.yml").write_text("on: push\npermissions:\n  contents: read\n")
        (t / ".github/workflows/pub.yml").write_text("jobs:\n  b:\n    permissions:\n      packages: write\n")
        (t / ".github/workflows/sec.yml").write_text("env:\n  X: ${{ secrets.TOKEN }}\n")
        (t / ".github/workflows/tok.yml").write_text("env:\n  X: ${{ secrets.GITHUB_TOKEN }}\n")
        (t / "CODEOWNERS").write_text("/.github/workflows/pub.yml @o\n/.github/workflows/gone.yml @o\n")
        got = check(t)
        want = ["sec.yml", "gone.yml"]
        if len(got) != 2 or not all(any(w in g for g in got) for w in want) or any("plain" in g or "tok.yml" in g for g in got):
            print("[self-test FAIL] expected refusals for sec.yml and gone.yml only, got:", got)
            return 1
    print("[self-test ok] an unowned sensitive workflow and a stale CODEOWNERS line are refused")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--repo", default=str(Path(__file__).resolve().parents[2]))
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args(argv)
    if a.self_test:
        return self_test()
    problems = check(Path(a.repo))
    for p in problems:
        print(p)
    if problems:
        print(f"check-sensitive-workflows-owned: {len(problems)} problem(s) (ADR 1324 decision 2)")
        return 1
    print("check-sensitive-workflows-owned: ok, every workflow that can reach a secret, publish or sign is in CODEOWNERS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
