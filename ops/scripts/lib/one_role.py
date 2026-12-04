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
own play on the hosts named (tests/one-role-route.bats checks every line).

    one_role.py check --repo DIR -- <ansible-playbook arguments>

The route is taken when any argument names one-role.yml. On it, one-role.yml is
the only playbook, extra vars are given only as -e key=value with plain values
(no @file, JSON, quotes, or attached or abbreviated options, any of which could
set a value other than the one checked), the hosts are plain group or host
names (no pattern, range, exclusion or `all`), and GOAT_SKIP_ANSIBLE_PREFLIGHT
is refused: the route exists so that a one-role fix runs with every check.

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
# Plain group or host names, joined by ":" or ",": no pattern, range, exclusion or intersection.
NAME = r"[A-Za-z0-9_][A-Za-z0-9_.-]*"
HOSTS = re.compile(rf"{NAME}(?:[:,]{NAME})*")
# One -e value on the route: key=value pairs, each value without quotes, spaces or braces.
VAR_LIST = re.compile(r"[A-Za-z_][A-Za-z0-9_]*=[^\s'\"{}\[\]]*(?:\s+[A-Za-z_][A-Za-z0-9_]*=[^\s'\"{}\[\]]*)*")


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


def playbooks(args):
    """Positional arguments that name a playbook (not an option's value)."""
    return [a for i, a in enumerate(args)
            if a.endswith((".yml", ".yaml")) and not a.startswith(("-", "@"))
            and (i == 0 or args[i - 1] not in VALUE_FLAGS)]


def on_route(args):
    """Whether any argument names one-role.yml, wherever it sits."""
    return any(os.path.basename(a) == PLAY for a in args if not a.startswith("-"))


def refuse(what, fixes):
    print(f"ansible-preflight: {CODE} REFUSE — {what}; nothing was run.", file=sys.stderr)
    for f in fixes:
        print(f"  {f}", file=sys.stderr)
    sys.exit(1)


def route_vars(args, usage):
    """The extra vars of a route command. Only `-e key=value` (or --extra-vars key=value)
    with plain values: an @file, JSON, a quoted value or an attached or abbreviated
    option could set a value other than the one judged here, and is refused."""
    out = {}
    plain = f"on {PLAY}, give every extra var as -e key=value, one plain value each, so the values judged are the ones the play gets"
    for i, a in enumerate(args):
        if (a.startswith("-e") and a != "-e") or (a.startswith("--ex") and a != "--extra-vars"):
            refuse(f"{a!r} sets extra vars in a form the route does not read", [plain, usage])
        if a in ("-e", "--extra-vars"):
            val = args[i + 1] if i + 1 < len(args) else ""
            if not VAR_LIST.fullmatch(val):
                refuse(f"the extra vars {val!r} are not plain key=value pairs", [plain, usage])
            for tok in val.split():
                k, v = tok.split("=", 1)
                out[k] = v
    return out


def check(repo, args):
    if not on_route(args):
        return
    usage = f"run: ansible-preflight.sh -i <inventory> {PLAY} -e goat_one_role=<role> -e goat_one_role_hosts=<group or host>"
    if os.environ.get("GOAT_SKIP_ANSIBLE_PREFLIGHT") == "1":
        refuse(f"{PLAY} does not run with GOAT_SKIP_ANSIBLE_PREFLIGHT=1: the route exists so that a one-role fix runs with every check",
               ["unset GOAT_SKIP_ANSIBLE_PREFLIGHT and re-run; a refusal names what to fix"])
    books = playbooks(args)
    if [os.path.basename(b) for b in books] != [PLAY]:
        refuse(f"{PLAY} runs alone; this command names the playbooks {books}", [usage])
    roles = listed(repo)
    if roles is None:
        refuse(f"{LIST} is missing, so no role may run through {PLAY}", [usage])
    ev = route_vars(args, usage)
    role = ev.get("goat_one_role", "")
    if not role:
        refuse(f"{PLAY} needs the role on the command line, -e goat_one_role=<role>", [usage, f"the roles it may run are listed in {LIST}"])
    if not ROLE_NAME.fullmatch(role) or role not in roles:
        refuse(f"the role {role!r} is not listed in {LIST}, so it does not run through {PLAY}",
               [f"listed: {', '.join(sorted(roles)) or '(none)'}",
                "a role is listed only when its own play is that role and nothing more; run any other role through its own play"])
    if not os.path.isdir(os.path.join(repo, "ops/ansible/roles", role)):
        refuse(f"the role {role!r} is listed but this tree has no ops/ansible/roles/{role}", [usage])
    hosts = ev.get("goat_one_role_hosts", "")
    if not hosts:
        refuse(f"{PLAY} needs the hosts on the command line, -e goat_one_role_hosts=<group or host>", [usage])
    if not HOSTS.fullmatch(hosts) or "all" in re.split(r"[:,]", hosts):
        refuse(f"goat_one_role_hosts={hosts} is not a plain list of group or host names; {PLAY} runs on the groups or hosts it is "
               "given by name, never all, a pattern, a range or an exclusion", [usage])
    print("one-role")


def main(argv):
    if len(argv) < 4 or argv[0] != "check" or argv[1] != "--repo" or (len(argv) > 3 and argv[3] != "--"):
        print("usage: one_role.py check --repo DIR -- <ansible-playbook arguments>", file=sys.stderr)
        return 2
    check(argv[2], argv[4:])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
