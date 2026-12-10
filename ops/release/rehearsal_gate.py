#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# rehearsal_gate.py — a play deploys a rehearsed component only at a digest its
# latest passing lab rehearsal tested (error GB-397).
#
# A deployment that rehearses a change in the lab before a goatnet takes it
# turns the gate on in its ladder (ops/release/ladder.yaml: `rehearsals:
# required`) and records the exact image digests each rehearsal ran, one file
# per rehearsal, in ops/release/rehearsals/<name>.yaml:
#
#   rehearsal: enc-wave1            # the change rehearsed; several files may share it
#   result: pass                    # pass | fail | retired; only pass governs
#   recorded: "2026-12-10"          # ISO date; the newest passing record per component wins
#   goatnets: [zagros_dev]          # fleet-pins goatnets the record governs
#   components:
#     app:                          # a fleet-pins component
#       digest: sha256:...          # the digest the rehearsal deployed and probed
#       rollback: [sha256:...]      # digests a rollback may deploy (allowed too)
#       evidence: "job name, steps" # what tested it; read by people, not by the gate
#
# Before a play deploys a fleet component to a member group of a governed
# goatnet, the digest it would deploy (the group's rendered pins.yml value, or
# an -e override of the component's image variable) must be the record's digest
# or one of its rollback digests. Any other digest is refused, each mismatch
# named with the rendered and the rehearsed digest.
#
# Fails closed:
#   - `rehearsals: required` with no records directory, or no record in it;
#   - a records directory holding a record that cannot be read, has an unknown
#     result, or names a goatnet or component fleet-pins does not declare;
#   - a play that deploys a governed component (its own file or any play it
#     imports) when a host pattern of the play (-l, -e target=..., or its literal
#     hosts:) cannot be resolved to member groups through the -i inventories.
# Passes: no `rehearsals:` key and no records directory (no records configured);
# a component no passing record names; a goatnet no record governs; listing and
# check-only runs.
#
# Usage:
#   rehearsal_gate.py play --repo R -- <ansible-playbook args>
#     exit 0 pass, 1 refused, 2 the records cannot be read. One JSON object per
#     decision on stdout.

import datetime
import fnmatch
import json
import os
import re
import sys

try:
    import yaml
except ImportError:  # pragma: no cover - the deploy toolchain installs PyYAML
    sys.exit("rehearsal_gate.py needs PyYAML")

CODE = "GB-397"
RECORDS = "ops/release/rehearsals"
RESULTS = {"pass", "fail", "retired"}
NON_MUTATING = {"--list-tasks", "--list-hosts", "--list-tags", "--syntax-check", "--check", "-C"}
# ansible-playbook flags that take a value as the next argument.
VALUE_FLAGS = {"-i", "--inventory", "--inventory-file", "-e", "--extra-vars", "-l", "--limit",
               "-t", "--tags", "--skip-tags", "-u", "--user", "-f", "--forks", "--vault-id",
               "--vault-password-file", "--vault-pass-file", "-M", "--module-path",
               "--become-user", "-c", "--connection", "-T", "--timeout", "--private-key",
               "--key-file", "--ssh-common-args", "--sftp-extra-args", "--scp-extra-args",
               "--ssh-extra-args", "--start-at-task", "--become-method", "--become-password-file",
               "--connection-password-file"}
SHORT_ATTACHED = {"-i": "inventory", "-e": "extra", "-l": "limit"}
LONG_EQ = {"--inventory": "inventory", "--inventory-file": "inventory",
           "--extra-vars": "extra", "--limit": "limit"}


class RecordError(Exception):
    pass


class Unresolved(Exception):
    pass


def _load(path):
    with open(path) as f:
        return yaml.safe_load(f) or {}


def _digest(ref):
    ref = str(ref or "").strip().strip('"').strip("'")
    return ref.split("@", 1)[1] if "@" in ref else ref


def _short(d):
    return d.split(":", 1)[-1][:12] if d else "(none)"


# ---------------------------------------------------------------- arguments

def parse_args(args):
    """Split ansible-playbook argv into playbooks, inventories, extra-vars and limits."""
    out = {"playbooks": [], "inventory": [], "extra": [], "limit": [], "non_mutating": False}
    i = 0
    while i < len(args):
        a = args[i]
        if a in NON_MUTATING:
            out["non_mutating"] = True
        if a in ("-i", "--inventory", "--inventory-file", "-e", "--extra-vars", "-l", "--limit"):
            kind = SHORT_ATTACHED.get(a) or LONG_EQ[a]
            if i + 1 < len(args):
                out[kind].append(args[i + 1])
            i += 2
            continue
        if a.startswith("--") and "=" in a:
            flag, val = a.split("=", 1)
            if flag in LONG_EQ:
                out[LONG_EQ[flag]].append(val)
            i += 1
            continue
        if a[:2] in SHORT_ATTACHED and len(a) > 2 and not a.startswith("--"):
            out[SHORT_ATTACHED[a[:2]]].append(a[2:])
            i += 1
            continue
        if a in VALUE_FLAGS:
            i += 2
            continue
        if not a.startswith("-") and a.endswith((".yml", ".yaml")):
            out["playbooks"].append(a)
        i += 1
    return out


def extra_vars(values, cwd):
    out = {}
    for val in values:
        if val.startswith("@"):
            path = val[1:]
            path = path if os.path.isabs(path) else os.path.join(cwd, path)
            try:
                data = _load(path)
            except (OSError, yaml.YAMLError) as e:
                raise Unresolved("extra-vars file %s cannot be read (%s)" % (val[1:], e))
            if not isinstance(data, dict):
                raise Unresolved("extra-vars file %s is not a mapping" % val[1:])
            out.update(data)
            continue
        s = val.strip()
        if s.startswith("{"):
            try:
                out.update(json.loads(s))
                continue
            except ValueError:
                try:
                    data = yaml.safe_load(s)
                    if isinstance(data, dict):
                        out.update(data)
                        continue
                except yaml.YAMLError:
                    pass
                raise Unresolved("extra-vars %r cannot be read" % s[:60])
        for tok in re.findall(r"""(\S+?=(?:"[^"]*"|'[^']*'|\S*))""", s):
            k, v = tok.split("=", 1)
            out[k] = v.strip('"').strip("'")
    return out


# ---------------------------------------------------------------- inventories

def read_inventory(path):
    """group -> set of hosts, and group -> child groups, from an INI or YAML inventory."""
    hosts, children = {}, {}
    if path.endswith((".yml", ".yaml")):
        data = _load(path)

        def walk(name, node):
            hosts.setdefault(name, set())
            node = node or {}
            for h in (node.get("hosts") or {}):
                hosts[name].add(h)
            for c, cn in (node.get("children") or {}).items():
                children.setdefault(name, set()).add(c)
                walk(c, cn)
        for g, node in (data or {}).items():
            walk(g, node)
        return hosts, children
    section, kind = None, None
    with open(path) as f:
        for raw in f:
            line = raw.split("#", 1)[0].split(";", 1)[0].strip() if not raw.lstrip().startswith(("#", ";")) else ""
            if not line:
                continue
            m = re.match(r"^\[([^\]:]+)(?::(\w+))?\]$", line)
            if m:
                section, kind = m.group(1), m.group(2)
                hosts.setdefault(section, set())
                continue
            if section is None:
                hosts.setdefault("ungrouped", set()).add(line.split()[0])
                continue
            if kind == "children":
                children.setdefault(section, set()).add(line.split()[0])
            elif kind is None:
                hosts[section].add(line.split()[0])
    return hosts, children


def inventory(paths, cwd):
    hosts, children = {}, {}
    for p in paths:
        for one in p.split(","):
            one = one.strip()
            if not one:
                continue
            full = one if os.path.isabs(one) else os.path.join(cwd, one)
            if not os.path.isfile(full):
                raise Unresolved("inventory %s is not a file the gate can read" % one)
            h, c = read_inventory(full)
            for g, s in h.items():
                hosts.setdefault(g, set()).update(s)
            for g, s in c.items():
                children.setdefault(g, set()).update(s)

    def members(g, seen=None):
        seen = seen or set()
        if g in seen:
            return set()
        seen.add(g)
        out = set(hosts.get(g, set()))
        for c in children.get(g, set()):
            out |= members(c, seen)
        return out
    return {g: members(g) for g in set(hosts) | set(children)}


# ---------------------------------------------------------------- patterns

def resolve_pattern(pattern, groups, inv):
    """The member groups a host pattern reaches. Raises Unresolved when the gate cannot tell."""
    pattern = str(pattern).strip()
    if not pattern:
        raise Unresolved("an empty host pattern")
    if "{{" in pattern:
        raise Unresolved("host pattern %r is a template the gate cannot render" % pattern)
    reached = set()
    for term in re.split(r"[:,]", pattern):
        term = term.strip()
        if not term or term.startswith("!"):
            continue  # an exclusion narrows; it never adds a group
        term = term.lstrip("&")
        if term.startswith("@"):
            raise Unresolved("limit file %s" % term)
        if term in ("all", "*"):
            reached |= set(groups)
            continue
        if term in groups:
            reached.add(term)
            continue
        if term in inv:
            # A group the inventory knows that is not a member group: the member
            # groups whose hosts it reaches.
            hs = inv[term]
            reached |= {g for g in groups if hs & inv.get(g, set())}
            if hs:
                continue
        if any(ch in term for ch in "*?[") or term.startswith("~"):
            if term.startswith("~"):
                raise Unresolved("regex host pattern %s" % term)
            names = set(inv) | {h for hs in inv.values() for h in hs}
            hit = [n for n in names if fnmatch.fnmatchcase(n, term)]
            if not hit:
                raise Unresolved("host pattern %s matches nothing in the inventory" % term)
            for n in hit:
                hs = inv.get(n, {n})
                reached |= {g for g in groups if hs & inv.get(g, set()) or n == g}
            continue
        owners = {g for g in groups if term in inv.get(g, set())}
        if owners:
            reached |= owners
            continue
        if term in inv:
            continue  # a known, empty group reaches nothing
        raise Unresolved("host %s is in no inventory given with -i" % term)
    return reached


# ---------------------------------------------------------------- plays

IMPORT_KEYS = ("import_playbook", "ansible.builtin.import_playbook", "include")


def plays_reached(playbook, ansible_dir, cwd, seen=None):
    """The play files a playbook runs: itself and every playbook it imports, recursively,
    with the literal hosts: of each play."""
    seen = seen if seen is not None else {}
    path = playbook if os.path.isabs(playbook) else os.path.join(cwd, playbook)
    if not os.path.isfile(path):
        alt = os.path.join(ansible_dir, os.path.basename(playbook))
        path = alt if os.path.isfile(alt) else path
    key = os.path.realpath(path)
    if key in seen:
        return seen
    seen[key] = {"name": os.path.basename(path), "hosts": []}
    try:
        docs = _load(path)
    except (OSError, yaml.YAMLError) as e:
        raise Unresolved("playbook %s cannot be read (%s)" % (playbook, e))
    for play in docs if isinstance(docs, list) else []:
        if not isinstance(play, dict):
            continue
        imp = next((play[k] for k in IMPORT_KEYS if k in play), None)
        if imp is not None:
            if "{{" in str(imp):
                raise Unresolved("playbook %s imports a templated playbook %r" % (playbook, imp))
            plays_reached(str(imp), ansible_dir, os.path.dirname(path), seen)
            continue
        if "hosts" in play:
            seen[key]["hosts"].append(play["hosts"])
    return seen


# ---------------------------------------------------------------- records

def configured(repo):
    try:
        ladder = _load(os.path.join(repo, "ops/release/ladder.yaml"))
    except FileNotFoundError:
        ladder = {}
    except yaml.YAMLError as e:
        raise RecordError("ops/release/ladder.yaml: not YAML (%s)" % e)
    req = (ladder or {}).get("rehearsals")
    if req not in (None, "required"):
        raise RecordError("ops/release/ladder.yaml: rehearsals: must be required (or absent), not %r" % req)
    return req == "required"


def _date(v, path):
    if isinstance(v, datetime.date):
        return v
    try:
        return datetime.date.fromisoformat(str(v))
    except ValueError:
        raise RecordError("%s: recorded %r is not an ISO date" % (path, v))


def load_records(repo, pins):
    """Every passing record. Raises RecordError on anything the gate cannot trust."""
    required = configured(repo)
    d = os.path.join(repo, RECORDS)
    if not os.path.isdir(d):
        if required:
            raise RecordError("ops/release/ladder.yaml sets rehearsals: required, but %s does not exist" % RECORDS)
        return []
    goatnets = set((pins.get("goatnets") or {}))
    comps = set((pins.get("components") or {}))
    out, seen_any = [], False
    for name in sorted(os.listdir(d)):
        path = os.path.join(RECORDS, name)
        if name.startswith("."):
            continue
        if not name.endswith((".yaml", ".yml")):
            raise RecordError("%s: not a .yaml record" % path)
        seen_any = True
        try:
            rec = _load(os.path.join(repo, path))
        except yaml.YAMLError as e:
            raise RecordError("%s: not YAML (%s)" % (path, str(e).splitlines()[0]))
        if not isinstance(rec, dict):
            raise RecordError("%s: not a mapping" % path)
        if rec.get("result") not in RESULTS:
            raise RecordError("%s: result %r is not one of %s" % (path, rec.get("result"), ", ".join(sorted(RESULTS))))
        for key in ("rehearsal", "recorded", "goatnets", "components"):
            if not rec.get(key):
                raise RecordError("%s: a record needs %s" % (path, key))
        if not isinstance(rec["goatnets"], list) or not isinstance(rec["components"], dict):
            raise RecordError("%s: goatnets is a list and components a mapping" % path)
        for g in rec["goatnets"]:
            if g not in goatnets:
                raise RecordError("%s: goatnet %s is not a goatnet of ops/pins/fleet-pins.yaml" % (path, g))
        for comp, spec in rec["components"].items():
            if comp not in comps:
                raise RecordError("%s: component %s is not a component of ops/pins/fleet-pins.yaml" % (path, comp))
            if not isinstance(spec, dict) or not re.match(r"^sha256:[0-9a-f]{64}$", str(spec.get("digest", ""))):
                raise RecordError("%s: component %s needs digest: sha256:<64 hex>" % (path, comp))
            rb = spec.get("rollback") or []
            if not isinstance(rb, list) or not all(re.match(r"^sha256:[0-9a-f]{64}$", str(x)) for x in rb):
                raise RecordError("%s: component %s rollback is a list of sha256:<64 hex>" % (path, comp))
        rec["_date"] = _date(rec["recorded"], path)
        rec["_path"] = path
        if rec["result"] == "pass":
            out.append(rec)
    if required and not seen_any:
        raise RecordError("ops/release/ladder.yaml sets rehearsals: required, but %s holds no record" % RECORDS)
    return out


def governing(records, comp, goatnet):
    best = None
    for rec in records:
        if goatnet not in rec["goatnets"] or comp not in rec["components"]:
            continue
        if best is None or (rec["_date"], rec["_path"]) > (best["_date"], best["_path"]):
            best = rec
    return best


def decide(rec, comp, goatnet, group, digest):
    spec = rec["components"][comp]
    want = spec["digest"]
    rollback = list(spec.get("rollback") or [])
    base = {"component": comp, "goatnet": goatnet, "group": group, "digest": digest,
            "rehearsed": want, "record": rec["_path"], "code": CODE}
    if digest == want:
        return dict(base, decision="pass", message="rehearsal: %s %s is the digest %s rehearsed (%s)"
                    % (comp, _short(digest), rec["rehearsal"], rec["_path"]))
    if digest in rollback:
        return dict(base, decision="pass", message="rehearsal: %s %s is a rollback digest of %s (%s)"
                    % (comp, _short(digest), rec["rehearsal"], rec["_path"]))
    return dict(base, decision="refuse",
                message=("%s rehearsal: %s on %s would deploy %s, but %s (%s) rehearsed %s%s. "
                         "Render the rehearsed digest, or rehearse this one and record it"
                         % (CODE, comp, group, digest or "no pin (none rendered)", rec["rehearsal"],
                            rec["_path"], want, " (rollback: %s)" % ", ".join(rollback) if rollback else "")))


# ---------------------------------------------------------------- the play

def play_decisions(repo, args, cwd):
    a = parse_args(args)
    if a["non_mutating"] or not a["playbooks"]:
        return []
    pins = _load(os.path.join(repo, "ops/pins/fleet-pins.yaml"))
    records = load_records(repo, pins)
    if not records:
        return []
    comps = pins.get("components") or {}
    member_of = {m: g for g, spec in (pins.get("goatnets") or {}).items() for m in (spec.get("members") or [])}
    ansible_dir = os.path.join(repo, "ops/ansible")

    def names(name, c):
        return {c.get("deploy_playbook"), "%s-deploy.yml" % (c.get("ledger_component") or name),
                "%s-deploy.yml" % name, "%s.yml" % name}

    gated = {n for rec in records for n in rec["components"]}
    plays = {}
    for pb in a["playbooks"]:
        plays.update(plays_reached(pb, ansible_dir, cwd))
    play_names = {p["name"] for p in plays.values()}
    direct = {n for n, c in comps.items() if play_names & names(n, c)}
    judged = sorted(n for n, c in comps.items()
                    if n in gated and c.get("var")
                    and (n in direct or set(c.get("coupled_with") or []) & direct))
    if not judged:
        return []

    ev = extra_vars(a["extra"], cwd)
    inv = inventory(a["inventory"], cwd)
    groups = set(member_of)
    # Which hosts the play reaches: the limit narrows; without one, every play's
    # hosts (its literal pattern, or the -e variable it names) is what runs.
    if a["limit"]:
        patterns = a["limit"]
    else:
        patterns = []
        for p in plays.values():
            for h in p["hosts"]:
                h = str(h)
                m = re.match(r"^\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*(\|[^}]*)?\}\}$", h.strip())
                if m:
                    if m.group(1) not in ev:
                        raise Unresolved("play hosts %s names -e %s, which is not given" % (h, m.group(1)))
                    patterns.append(str(ev[m.group(1)]))
                else:
                    patterns.append(h)
    reached = set()
    for pat in patterns:
        reached |= resolve_pattern(pat, groups, inv)
    if a["limit"]:
        # -e target=<group> with a -l: the play runs on the intersection; judge the
        # groups both name when the target names member groups.
        targets = set()
        for v in ev.values():
            for t in re.split(r"[:,]", str(v)):
                if t.strip() in groups:
                    targets.add(t.strip())
        if targets:
            reached &= targets
    out = []
    for name in judged:
        c = comps[name]
        for grp in sorted(reached):
            rec = governing(records, name, member_of[grp])
            if rec is None:
                continue
            if c["var"] in ev:
                digest = _digest(ev[c["var"]])
            else:
                digest = ""
                try:
                    with open(os.path.join(repo, "ops/ansible/group_vars", grp, "pins.yml")) as f:
                        for line in f:
                            if line.startswith(c["var"] + ":"):
                                digest = _digest(line.split(":", 1)[1])
                except FileNotFoundError:
                    pass  # no pins file: digest stays empty and is refused
            out.append(decide(rec, name, member_of[grp], grp, digest))
    return out


def main(argv):
    if not argv or argv[0] != "play" or "--repo" not in argv:
        sys.stderr.write("usage: rehearsal_gate.py play --repo R -- <ansible-playbook args>\n")
        return 2
    i = argv.index("--repo")
    repo = argv[i + 1]
    rest = argv[i + 2:]
    rest = rest[1:] if rest[:1] == ["--"] else rest
    try:
        ds = play_decisions(repo, rest, os.getcwd())
    except RecordError as e:
        print(json.dumps({"decision": "refuse", "code": CODE, "message": "%s rehearsal: %s" % (CODE, e)}))
        return 2
    except Unresolved as e:
        print(json.dumps({"decision": "refuse", "code": CODE,
                          "message": "%s rehearsal: the play deploys a rehearsed component and %s, so the gate "
                                     "cannot tell which goatnet it reaches. Name its member group with -l or "
                                     "-e target=, and its inventory with -i" % (CODE, e)}))
        return 1
    except (OSError, yaml.YAMLError, TypeError, ValueError, KeyError) as e:
        print(json.dumps({"decision": "refuse", "code": CODE,
                          "message": "%s rehearsal: the gate could not read its inputs (%s: %s)"
                                     % (CODE, type(e).__name__, e)}))
        return 2
    for d in ds:
        print(json.dumps(d))
    return 1 if any(d["decision"] == "refuse" for d in ds) else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
