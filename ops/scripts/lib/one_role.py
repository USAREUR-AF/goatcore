#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""The one-role route: what ansible-preflight.sh checks before it runs
ops/ansible/one-role.yml.

one-role.yml runs one role on the hosts the command names:

    ops/scripts/ansible-preflight.sh -i <inventory> one-role.yml \\
        -e goat_one_role=<role> -e goat_one_role_hosts=<group or host>

Only a role listed in ops/ansible/one-role-roles.txt may run this way. Each line
names a role, its own play, a play that is that role and nothing more (no
pre_tasks, tasks, post_tasks or vars), so running the role alone is running its
own play on the hosts named (tests/one-role-route.bats checks every line), and
the extra vars the role takes on the route, the ones its own play documents.

    one_role.py check --repo DIR -- <ansible-playbook arguments>

The route is taken when any argument names one-role.yml. On it:
  - GOAT_SKIP_ANSIBLE_PREFLIGHT is refused: the route exists so that a one-role
    fix runs with every check;
  - only the options in VALUE_OPTS and FLAG_OPTS, written in full, and -v…;
    nothing that sets extra vars another way, skips or starts part way through
    the role's tasks, or loads code from elsewhere;
  - extra vars only as -e key=value with plain values, and only the route's two
    and the keys listed for the role;
  - this tree's ops/ansible/one-role.yml as the only playbook, inventories that
    are files of this tree, an ansible.cfg of this tree in force (run from
    ops/ansible), and every path in Ansible's config, inventory, roles,
    collections, module and plugin variables inside this tree;
  - hosts that are plain group or host names, never `all`, a pattern, a range
    or an exclusion.

Exit 0 with nothing on stdout when the play is not one-role.yml; exit 0 printing
`one-role`, then NAME=VALUE lines that pin Ansible's module and plugin paths to
this tree (ansible-preflight.sh exports them), when the route's checks pass (ansible-preflight.sh then asks
fresh-source.sh for a reviewed source); exit 1 with a GB-537 refusal on stderr
otherwise; exit 2 on a usage error. Standard library only.
"""
import configparser
import os
import re
import subprocess
import sys

CODE = "GB-537"
PLAY = "one-role.yml"
LIST = "ops/ansible/one-role-roles.txt"
ROUTE_VARS = ("goat_one_role", "goat_one_role_hosts")
# The ansible-playbook options a route command may carry, exactly as written here
# (no attached short values, no abbreviations, -v repeated): nothing that sets
# extra vars another way, skips or starts part way through the role's tasks, or
# loads modules, plugins or a connection from elsewhere.
VALUE_OPTS = {"-i", "--inventory", "-e", "--extra-vars", "-l", "--limit", "-u", "--user", "-f", "--forks",
              "-T", "--timeout", "--private-key", "--key-file", "--ssh-common-args", "--ssh-extra-args",
              "--scp-extra-args", "--sftp-extra-args", "--vault-id", "--vault-password-file", "--vault-pass-file",
              "--become-user"}
FLAG_OPTS = {"-b", "--become", "-C", "--check", "-D", "--diff", "-K", "--ask-become-pass", "-k", "--ask-pass",
             "-J", "--ask-vault-pass", "--ask-vault-password", "--list-hosts", "--list-tasks", "--list-tags",
             "--syntax-check", "--verbose", "--flush-cache", "--force-handlers"}
VERBOSE = re.compile(r"-v+")
# Environment that points Ansible at a config, inventory, roles, collections,
# modules or plugins: each path in it must be inside this tree.
PATH_ENV = {"ANSIBLE_HOME", "ANSIBLE_CONFIG", "ANSIBLE_INVENTORY", "ANSIBLE_ROLES_PATH", "ANSIBLE_COLLECTIONS_PATH",
            "ANSIBLE_COLLECTIONS_PATHS", "ANSIBLE_LIBRARY", "ANSIBLE_MODULE_UTILS", "ANSIBLE_PLAYBOOK_DIR"}
PLUGIN_ENV = re.compile(r"ANSIBLE_[A-Z_]*PLUGINS")
# Where Ansible looks for modules and plugins by default includes the operator's
# home (~/.ansible/plugins/...), where a file could replace a module a listed role
# calls by its short name. On the route each of these is pinned to this tree: the
# value the environment (checked above) or ansible.cfg gives it, else
# ops/ansible/<the ansible.cfg key>.
PINNED = {"ANSIBLE_LIBRARY": "library", "ANSIBLE_MODULE_UTILS": "module_utils"}
PINNED.update({f"ANSIBLE_{t.upper()}_PLUGINS": f"{t}_plugins" for t in (
    "action", "become", "cache", "callback", "cliconf", "connection", "doc_fragment", "filter", "httpapi",
    "inventory", "lookup", "netconf", "strategy", "terminal", "test", "vars")})
# Environment that selects or skips tasks: the role would run half-done.
TAG_ENV = ("ANSIBLE_RUN_TAGS", "ANSIBLE_SKIP_TAGS")
ROLE_NAME = re.compile(r"[a-z0-9][a-z0-9_-]*")
KEY = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
# Plain group or host names, joined by ":" or ",": no pattern, range, exclusion or intersection.
NAME = r"[A-Za-z0-9_][A-Za-z0-9_.-]*"
HOSTS = re.compile(rf"{NAME}(?:[:,]{NAME})*")
# One -e value on the route: key=value pairs, each value without quotes, spaces or braces.
VAR_LIST = re.compile(r"[A-Za-z_][A-Za-z0-9_]*=[^\s'\"{}\[\]]*(?:\s+[A-Za-z_][A-Za-z0-9_]*=[^\s'\"{}\[\]]*)*")


def listed(repo):
    """{role: (its own play, the extra vars it takes)} from the list; None when the list is missing."""
    try:
        with open(os.path.join(repo, LIST)) as f:
            lines = f.read().splitlines()
    except FileNotFoundError:
        return None
    out = {}
    for line in lines:
        parts = line.split("#", 1)[0].split()
        if len(parts) >= 2:
            out[parts[0]] = (parts[1], set(parts[2:]))
    return out


def refuse(what, fixes):
    print(f"ansible-preflight: {CODE} REFUSE — {what}; nothing was run.", file=sys.stderr)
    for f in fixes:
        print(f"  {f}", file=sys.stderr)
    sys.exit(1)


def inside(repo, path):
    real = os.path.realpath(os.path.expanduser(path))
    return real == repo or real.startswith(repo + os.sep)


def ignored(repo, path):
    """Whether git ignores the path in this tree (a local file no commit records)."""
    return subprocess.run(["git", "-C", repo, "check-ignore", "-q", "--", os.path.realpath(path)],
                          capture_output=True).returncode == 0


def on_route(args):
    """Whether any argument that is not an option names one-role.yml, wherever it sits."""
    return any(os.path.basename(a) == PLAY for a in args if not a.startswith("-"))


def parse(args, usage):
    """(playbooks, extra vars, inventories) of a route command; refuses what the route does not take."""
    books, ev, invs = [], {}, []
    plain = f"on {PLAY}, give every extra var as -e key=value, one plain value each, so the values judged are the ones the play gets"
    i = 0
    while i < len(args):
        a = args[i]
        if not a.startswith("-") or a == "-":
            books.append(a)
            i += 1
            continue
        opt, val = a, None
        if a.startswith("--") and "=" in a:
            opt, val = a.split("=", 1)
        if opt in VALUE_OPTS:
            if val is None:
                if i + 1 >= len(args):
                    refuse(f"{opt} needs a value", [usage])
                val = args[i + 1]
                i += 1
            if opt in ("-e", "--extra-vars"):
                if not VAR_LIST.fullmatch(val):
                    refuse(f"the extra vars {val!r} are not plain key=value pairs", [plain, usage])
                for tok in val.split():
                    k, v = tok.split("=", 1)
                    ev[k] = v
            elif opt in ("-i", "--inventory"):
                invs.append(val)
        elif val is not None or not (opt in FLAG_OPTS or VERBOSE.fullmatch(opt)):
            refuse(f"{a!r} is not an option {PLAY} takes: it could set extra vars another way, skip or start part way "
                   "through the role's tasks, or load code from elsewhere",
                   [plain, "options it takes: " + " ".join(sorted(VALUE_OPTS | FLAG_OPTS)) + " -v…", usage])
        i += 1
    return books, ev, invs


def same_tree(repo, books, invs, usage):
    """The play, the working folder, the inventories, the config and Ansible's search paths are this tree's.
    Ansible reads the play's own folder (playbook_dir: roles, the list, group_vars) and the working
    folder (ansible.cfg and the relative paths in it) as given, not as resolved, so both must be
    ops/ansible itself, not a link to it."""
    here = os.path.realpath(os.path.join(repo, "ops/ansible"))
    if os.path.realpath(os.getcwd()) != here:
        refuse(f"the route runs from this tree's ops/ansible, not from {os.getcwd()}",
               ["cd ops/ansible && ../scripts/ansible-preflight.sh …", usage])
    for b in books:
        if b not in (PLAY, "./" + PLAY):
            refuse(f"the play is given as {b}; on the route it is {PLAY}, run from ops/ansible", [usage])
    if not os.path.isfile(PLAY) or os.path.islink(PLAY):
        refuse(f"ops/ansible/{PLAY} is missing or a link in this tree", [usage])
    if not invs:
        refuse(f"{PLAY} needs the inventory named with -i: the default one in ansible.cfg is a local file no commit records",
               ["give -i inventory/<file> for each inventory the run needs", usage])
    for inv in invs:
        if not os.path.isfile(inv) or not inside(repo, inv) or ignored(repo, inv):
            refuse(f"the inventory {inv} is not a file this tree's commits record (missing, a folder, outside the tree, or ignored by git)",
                   ["give the inventory files under ops/ansible/inventory that the tree carries", usage])
    for name in TAG_ENV:
        if os.environ.get(name):
            refuse(f"{name} is set, which would run only part of the role", [f"unset {name} and re-run"])
    for name, value in sorted(os.environ.items()):
        if name in PATH_ENV or PLUGIN_ENV.fullmatch(name):
            for part in re.split(r"[:,]", value):
                if "$" in part or (part and not inside(repo, part)):
                    refuse(f"{name} points Ansible at {part}, outside this tree or through a variable, so what runs would not be this tree's",
                           [f"unset {name}, or point it inside this tree by a plain path, and re-run"])
    cfg = os.environ.get("ANSIBLE_CONFIG") or "ansible.cfg"
    if not os.path.isfile(cfg) or not inside(repo, cfg):
        refuse(f"no ansible.cfg of this tree is in force (ANSIBLE_CONFIG unset and none in {os.getcwd()}), so Ansible would "
               "read a config from outside it", ["run from ops/ansible: cd ops/ansible && ../scripts/ansible-preflight.sh …", usage])


def pinned_paths(here):
    """NAME=VALUE lines pinning Ansible's module and plugin paths to this tree (PINNED)."""
    cfg = configparser.ConfigParser(interpolation=None, strict=False)
    cfg.read(os.path.join(here, "ansible.cfg"))
    out = []
    for name, key in sorted(PINNED.items()):
        value = os.environ.get(name) or cfg.get("defaults", key, fallback="") or key
        parts = [os.path.realpath(os.path.join(here, os.path.expanduser(p.strip())))
                 for p in re.split(r"[:,]", value) if p.strip()]
        out.append(f"{name}={os.pathsep.join(parts)}")
    return out


def check(repo, args):
    if not on_route(args):
        return
    repo = os.path.realpath(repo)
    usage = f"run from ops/ansible: ../scripts/ansible-preflight.sh -i <inventory> {PLAY} -e goat_one_role=<role> -e goat_one_role_hosts=<group or host>"
    if os.environ.get("GOAT_SKIP_ANSIBLE_PREFLIGHT") == "1":
        refuse(f"{PLAY} does not run with GOAT_SKIP_ANSIBLE_PREFLIGHT=1: the route exists so that a one-role fix runs with every check",
               ["unset GOAT_SKIP_ANSIBLE_PREFLIGHT and re-run; a refusal names what to fix"])
    books, ev, invs = parse(args, usage)
    if [os.path.basename(b) for b in books] != [PLAY]:
        refuse(f"{PLAY} runs alone; this command names the playbooks {books}", [usage])
    same_tree(repo, books, invs, usage)
    roles = listed(repo)
    if roles is None:
        refuse(f"{LIST} is missing, so no role may run through {PLAY}", [usage])
    role = ev.get("goat_one_role", "")
    if not role:
        refuse(f"{PLAY} needs the role on the command line, -e goat_one_role=<role>", [usage, f"the roles it may run are listed in {LIST}"])
    if not ROLE_NAME.fullmatch(role) or role not in roles:
        refuse(f"the role {role!r} is not listed in {LIST}, so it does not run through {PLAY}",
               [f"listed: {', '.join(sorted(roles)) or '(none)'}",
                "a role is listed only when its own play is that role and nothing more; run any other role through its own play"])
    if not os.path.isdir(os.path.join(repo, "ops/ansible/roles", role)):
        refuse(f"the role {role!r} is listed but this tree has no ops/ansible/roles/{role}", [usage])
    allowed = set(ROUTE_VARS) | roles[role][1]
    extra = sorted(k for k in ev if k not in allowed)
    if extra:
        refuse(f"the extra vars {', '.join(extra)} are not listed for {role} in {LIST}, so they do not run through {PLAY}",
               [f"{role} takes: {', '.join(sorted(roles[role][1])) or '(none)'}",
                "a key is listed for a role only when the role's own play documents it; run anything else through the role's own play"])
    hosts = ev.get("goat_one_role_hosts", "")
    if not hosts:
        refuse(f"{PLAY} needs the hosts on the command line, -e goat_one_role_hosts=<group or host>", [usage])
    if not HOSTS.fullmatch(hosts) or "all" in re.split(r"[:,]", hosts):
        refuse(f"goat_one_role_hosts={hosts} is not a plain list of group or host names; {PLAY} runs on the groups or hosts it is "
               "given by name, never all, a pattern, a range or an exclusion", [usage])
    print("one-role")
    for line in pinned_paths(os.path.realpath(os.path.join(repo, "ops/ansible"))):
        print(line)


def main(argv):
    if len(argv) < 4 or argv[0] != "check" or argv[1] != "--repo" or (len(argv) > 3 and argv[3] != "--"):
        print("usage: one_role.py check --repo DIR -- <ansible-playbook arguments>", file=sys.stderr)
        return 2
    check(argv[2], argv[4:])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
