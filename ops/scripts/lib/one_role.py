#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""The one-role route: what ansible-preflight.sh checks before it runs
ops/ansible/one-role.yml.

one-role.yml runs one role on the hosts the command names:

    ops/scripts/ansible-preflight.sh -i <inventory> one-role.yml \\
        -e goat_one_role=<role> -e goat_one_role_hosts=<group or host>

Only a role listed in ops/ansible/one-role-roles.txt may run this way. Each line
names a role and its own play, a play that is that role and nothing more (no
pre_tasks, tasks, post_tasks or vars), so running the role alone is running its
own play on other hosts (tests/one-role-route.bats checks every line). The hosts
are named on the command line and are never `all`.

    one_role.py check --repo DIR -- <ansible-playbook arguments>

Exit 0 with nothing on stdout when the play is not one-role.yml; exit 0 printing
`one-role` when the route's checks pass (ansible-preflight.sh then asks
fresh-source.sh for a reviewed source); exit 1 with a GB-537 refusal on stderr
otherwise; exit 2 on a usage error. Standard library only.
"""
import os
import re
import sys

CODE = "GB-537"
PLAY = "one-role.yml"
LIST = "ops/ansible/one-role-roles.txt"
# ansible-playbook options that take a value: the value is not the playbook.
VALUE_FLAGS = {"-i", "--inventory", "-e", "--extra-vars", "-l", "--limit", "-t", "--tags",
               "--skip-tags", "-u", "--user", "-f", "--forks", "--vault-id",
               "--vault-password-file", "-M", "--module-path", "--become-user", "-c",
               "--connection", "-T", "--timeout", "--private-key", "--ssh-common-args",
               "--start-at-task", "--become-method"}
ROLE_NAME = re.compile(r"[a-z0-9][a-z0-9_-]*")


def listed(repo):
    """{role: its own play} from the list; None when the list is missing."""
    try:
        with open(os.path.join(repo, LIST)) as f:
            lines = f.read().splitlines()
    except FileNotFoundError:
        return None
    out = {}
    for line in lines:
        parts = line.split("#", 1)[0].split()
        if len(parts) == 2:
            out[parts[0]] = parts[1]
    return out


def playbook(args):
    for i, a in enumerate(args):
        if a.endswith((".yml", ".yaml")) and not a.startswith("@") and (i == 0 or args[i - 1] not in VALUE_FLAGS):
            return os.path.basename(a)
    return None


def inline_vars(args):
    """The key=value pairs given with -e on the command line (not @file or JSON)."""
    out = {}
    for i, a in enumerate(args):
        val = None
        if a in ("-e", "--extra-vars") and i + 1 < len(args):
            val = args[i + 1]
        elif a.startswith("--extra-vars="):
            val = a.split("=", 1)[1]
        if val is None or val.startswith("@") or val.strip().startswith("{"):
            continue
        for tok in val.split():
            if "=" in tok:
                k, v = tok.split("=", 1)
                out[k] = v.strip('"').strip("'")
    return out


def refuse(what, fixes):
    print(f"ansible-preflight: {CODE} REFUSE — {what}; nothing was run.", file=sys.stderr)
    for f in fixes:
        print(f"  {f}", file=sys.stderr)
    sys.exit(1)


def check(repo, args):
    if playbook(args) != PLAY:
        return
    usage = f"run: ansible-preflight.sh -i <inventory> {PLAY} -e goat_one_role=<role> -e goat_one_role_hosts=<group or host>"
    roles = listed(repo)
    if roles is None:
        refuse(f"{LIST} is missing, so no role may run through {PLAY}", [usage])
    ev = inline_vars(args)
    role = ev.get("goat_one_role", "")
    if not role:
        refuse(f"{PLAY} needs the role on the command line, -e goat_one_role=<role>", [usage, f"the roles it may run are listed in {LIST}"])
    if not ROLE_NAME.fullmatch(role) or role not in roles:
        refuse(f"the role {role!r} is not listed in {LIST}, so it does not run through {PLAY}",
               [f"listed: {', '.join(sorted(roles)) or '(none)'}",
                "a role is listed only when its own play is that role and nothing more; run any other role through its own play"])
    if not os.path.isdir(os.path.join(repo, "ops/ansible/roles", role)):
        refuse(f"the role {role!r} is listed but this tree has no ops/ansible/roles/{role}", [usage])
    hosts = ev.get("goat_one_role_hosts", "").strip()
    if not hosts:
        refuse(f"{PLAY} needs the hosts on the command line, -e goat_one_role_hosts=<group or host>", [usage])
    terms = [t.strip().lstrip("!&") for t in re.split(r"[:,]", hosts)]
    if any(t in ("all", "*", "") for t in terms):
        refuse(f"goat_one_role_hosts={hosts} names every host; {PLAY} runs on the group or host it is given, never all", [usage])
    print("one-role")


def main(argv):
    if len(argv) < 4 or argv[0] != "check" or argv[1] != "--repo" or (len(argv) > 3 and argv[3] != "--"):
        print("usage: one_role.py check --repo DIR -- <ansible-playbook arguments>", file=sys.stderr)
        return 2
    check(argv[2], argv[4:])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
