#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""A change of role instead of a departure (ADR 1272 section 8).

    ops/scripts/offboard.sh <email-or-handle> --transition developer \\
        --goatnet <g> [--goatnet <g2>] --confirmed-by <handle> [--apply] [--yes]

`developer`: a platform admin becomes a developer. On each goatnet the
platform-admin demote runs (`goat admin platform-admin revoke`, without
`--full`): host SSH keys, operator keys, sponsorship, the admin login group,
the NetBird dashboard role and the password manager's Platform group are
removed; the login, the mesh devices and the fabric access are kept. Each
goatnet is read back: nothing of the admin role may remain, and the login must
still be active. The run writes a record with `kind: transition` beside the
departures, in the same directory.

The other transitions of ADR 1272 section 8 (organisation member to outside
collaborator, a move to another organisation) are designed, not built, and are
refused by name.
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

import offboard_departure
import offboard_driver
import offboard_subject

BUILT = {"developer": "platform admin to developer: the platform-admin demote"}
DESIGNED = {
    "outside-collaborator": "organisation member to outside collaborator",
    "organisation": "a move to another organisation",
}


def run(argv: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, text=True, capture_output=True, check=False, timeout=900)


def readback(status: dict) -> tuple[list[str], list[str]]:
    """What of the admin role is still held, and what of the kept access is gone."""
    held, lost = [], []
    for key, label in (("ssh_status", "host SSH keys"), ("sponsorship_status", "sponsorship")):
        value = status.get(key)
        if not isinstance(value, dict) or value.get("read_ok") is not True:
            held.append(f"{label} unreadable")
        elif value.get("present") is True:
            held.append(label)
    if not str(status.get("operator-key", "")).startswith("none"):
        held.append("operator keys: " + str(status.get("operator-key", "unread")))
    if "admin" in str(status.get("netbird-role", "")).lower():
        held.append("NetBird dashboard role: " + str(status.get("netbird-role")))
    if "PLATFORM-ADMIN" in str(status.get("ory", "")):
        held.append("login group PLATFORM-ADMIN")
    ory = status.get("ory_status")
    if not (isinstance(ory, dict) and ory.get("read_ok") is True
            and ory.get("identity_present") is True and ory.get("state") == "active"):
        lost.append("the login is not active")
    return held, lost


def main() -> int:
    repo = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("subject")
    parser.add_argument("--transition", required=True, metavar="TO")
    parser.add_argument("--goatnet", action="append", dest="goatnets", default=[])
    parser.add_argument("--confirmed-by", default="")
    parser.add_argument("--operator", default=os.getenv("GOAT_OPERATOR_HANDLE", ""))
    parser.add_argument("--github-user", default="")
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--yes", action="store_true")
    parser.add_argument("--effective", default=None)
    parser.add_argument("--departure-dir", type=Path, default=None)
    args = parser.parse_args()
    to = args.transition
    if to in DESIGNED:
        print(f"offboard: REFUSE — transition {to} ({DESIGNED[to]}) is designed, not built "
              "(ADR 1272 section 8)", file=sys.stderr)
        return 1
    if to not in BUILT:
        print(f"offboard: REFUSE — unknown transition {to}; built: {', '.join(BUILT)}", file=sys.stderr)
        return 1
    if not args.goatnets:
        parser.error("--goatnet <g> is required")
    directory = args.departure_dir or repo / offboard_departure.DIRECTORY
    try:
        if args.apply:
            offboard_departure.check_confirmer(
                args.confirmed_by, offboard_driver.declared_value(repo, "goat_offboard_confirmers"))
            if not offboard_departure.HANDLE.fullmatch(args.operator or ""):
                raise offboard_departure.Refusal("--operator or GOAT_OPERATOR_HANDLE is required")
        if args.effective is not None:
            offboard_departure.check_effective(args.effective)
        subjects = offboard_subject.resolve(repo / "ops/operators", args.subject, args.goatnets)
        login, _ = offboard_subject.resolve_github(subjects, args.github_user, False, repo / "ops/operators")
    except (offboard_departure.Refusal, offboard_subject.Refusal) as exc:
        print(f"offboard: REFUSE — {exc}", file=sys.stderr)
        return 1
    handle, email = subjects[0][1], subjects[0][2]
    print(f"\n==> transition {handle} to {to}: {BUILT[to]}")
    print("    removed on each goatnet: host SSH keys, operator keys, sponsorship, the admin "
          "login group, the NetBird dashboard role; the password manager's Platform group once")
    print("    kept: the login, the mesh devices, the fabric access")
    print(f"    goatnets: {' '.join(args.goatnets)}")
    if not args.apply:
        print("    PLAN ONLY: re-run with --apply --confirmed-by <handle>")
        return 0
    if not args.yes:
        if not sys.stdin.isatty():
            print("offboard: REFUSE — no terminal to confirm on; pass --yes", file=sys.stderr)
            return 1
        if input(f"    type the handle {handle} to change this role: ").strip() != handle:
            print("offboard: REFUSE — the handle typed did not match; nothing changed", file=sys.stderr)
            return 1
    rows, ok = [], True
    for index, (goatnet, _, _, _) in enumerate(subjects):
        argv = ["goat", "--context", f"{goatnet}-op", "admin", "platform-admin", "revoke", email,
                "--env", goatnet, "--apply", "--json"]
        if login:
            argv += ["--github", login]
        if index:
            argv.append("--no-1password")
        demote = run(argv)
        status_proc = run(["goat", "--context", f"{goatnet}-op", "admin", "platform-admin", "status",
                           email, "--env", goatnet, "--json", "--no-1password"])
        try:
            status = json.loads(status_proc.stdout) if status_proc.returncode == 0 else None
        except json.JSONDecodeError:
            status = None
        if demote.returncode or status is None:
            why = (demote.stderr.strip() or demote.stdout.strip()) if demote.returncode else "status unreadable"
            rows.append({"where": goatnet, "what": "platform-admin demote", "result": "FAILED",
                         "verified": False, "why": why.splitlines()[-1] if why else "failed"})
            ok = False
            continue
        held, lost = readback(status)
        verified = not held and not lost
        ok = ok and verified
        rows.append({"where": goatnet, "what": "platform-admin demote",
                     "result": "demoted" if verified else "FAILED", "verified": verified,
                     **({"why": "; ".join(held + lost)} if not verified else {})})
    print("\n==> result")
    for row in rows:
        print(f"    {row['where']:<12} {row['what']:<24} {row['result']:<8} "
              f"{'yes' if row['verified'] else 'NO':<4} {row.get('why', '')}".rstrip())
    effective = args.effective or offboard_departure.today()
    path = directory / f"{handle}-{effective}-transition.yml"
    value = offboard_departure.read(path) if path.exists() else {
        "schema": offboard_departure.SCHEMA, "kind": "transition", "handle": handle,
        "to": {"role": to}, "effective": effective, "confirmed_by": args.confirmed_by,
        "recorded_by": args.operator, "recorded_at": offboard_departure.utcnow(),
        "goatnets": [], "runs": [], "by_hand": []}
    value["goatnets"] = sorted(set(value.get("goatnets") or []) | set(args.goatnets))
    value["runs"].append({"at": offboard_departure.utcnow(), "operator": args.operator,
                          "outcome": "success" if ok else "failed", "rows": rows})
    value["state"] = offboard_departure.state_of(value)
    offboard_departure.write(path, value)
    print(f"\n==> transition record ({value['state']}): {path}")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
