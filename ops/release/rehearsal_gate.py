#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# rehearsal_gate.py — a goatnet runs a rehearsed component only at a digest its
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
#       rollback: [sha256:...]      # digests a rollback may put back (allowed too)
#       evidence: "job name, steps" # what tested it; read by people, not by the gate
#
# The rule does not depend on the play. Before any play reaches a member group
# of a governed goatnet, every component a governing record names must be
# pinned there, in the group's rendered pins.yml (or by an -e override of the
# component's image variable), to the record's digest or one of its rollback
# digests. A member group whose pins.yml does not pin the component does not
# run it and is not judged. The member groups a run reaches are found as the
# ladder gate finds them (ladder_gate.py: a member group named in an -e value or
# a -l term).
#
# Fails closed:
#   - `rehearsals: required` with no records directory, or no record in it;
#   - a record that cannot be read, has an unknown result, or names a goatnet
#     or component fleet-pins does not declare;
#   - a run that names no member group while an -i inventory it reads declares a
#     member group of a governed goatnet: the gate cannot tell which goatnet the
#     run reaches.
# Passes: no `rehearsals:` key and no records directory (no records configured);
# a goatnet no passing record governs; listing and check-only runs.
#
# Usage:
#   rehearsal_gate.py play --repo R -- <ansible-playbook args>
#     exit 0 pass, 1 refused, 2 the records cannot be read. One JSON object per
#     decision on stdout.

import datetime
import json
import os
import re
import sys

try:
    import yaml
except ImportError:  # pragma: no cover - the deploy toolchain installs PyYAML
    sys.exit("rehearsal_gate.py needs PyYAML")

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ladder_gate  # noqa: E402  (finds the member groups as the ladder gate does)

CODE = "GB-397"
RECORDS = "ops/release/rehearsals"
RESULTS = {"pass", "fail", "retired"}
DIGEST = re.compile(r"^sha256:[0-9a-f]{64}$")


class RecordError(Exception):
    pass


def _load(path):
    with open(path) as f:
        return yaml.safe_load(f) or {}


def _short(d):
    return d.split(":", 1)[-1][:12] if d else "(none)"


def configured(repo):
    try:
        ladder = _load(os.path.join(repo, "ops/release/ladder.yaml"))
    except FileNotFoundError:
        return False
    except yaml.YAMLError as e:
        raise RecordError("ops/release/ladder.yaml: not YAML (%s)" % str(e).splitlines()[0])
    req = (ladder or {}).get("rehearsals")
    if req not in (None, "required"):
        raise RecordError("ops/release/ladder.yaml: rehearsals: must be required (or absent), not %r" % req)
    return req == "required"


def load_records(repo, pins):
    """Every passing record. Raises RecordError on anything the gate cannot trust."""
    required = configured(repo)
    d = os.path.join(repo, RECORDS)
    if not os.path.isdir(d):
        if required:
            raise RecordError("ops/release/ladder.yaml sets rehearsals: required, but %s does not exist" % RECORDS)
        return []
    goatnets = set(pins.get("goatnets") or {})
    comps = set(pins.get("components") or {})
    out, seen = [], 0
    for name in sorted(os.listdir(d)):
        if name.startswith("."):
            continue
        path = os.path.join(RECORDS, name)
        if not name.endswith((".yaml", ".yml")):
            raise RecordError("%s: not a .yaml record" % path)
        seen += 1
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
            if not isinstance(spec, dict) or not DIGEST.match(str(spec.get("digest", ""))):
                raise RecordError("%s: component %s needs digest: sha256:<64 hex>" % (path, comp))
            rb = spec.get("rollback") or []
            if not isinstance(rb, list) or not all(DIGEST.match(str(x)) for x in rb):
                raise RecordError("%s: component %s rollback is a list of sha256:<64 hex>" % (path, comp))
        try:
            rec["_date"] = datetime.date.fromisoformat(str(rec["recorded"]))
        except ValueError:
            raise RecordError("%s: recorded %r is not an ISO date" % (path, rec["recorded"]))
        rec["_path"] = path
        if rec["result"] == "pass":
            out.append(rec)
    if required and not seen:
        raise RecordError("ops/release/ladder.yaml sets rehearsals: required, but %s holds no record" % RECORDS)
    return out


def governing(records, goatnet):
    """component -> the newest passing record that names it and governs the goatnet."""
    out = {}
    for rec in records:
        if goatnet not in rec["goatnets"]:
            continue
        for comp in rec["components"]:
            best = out.get(comp)
            if best is None or (rec["_date"], rec["_path"]) > (best["_date"], best["_path"]):
                out[comp] = rec
    return out


def rendered(repo, group, var):
    try:
        with open(os.path.join(repo, "ops/ansible/group_vars", group, "pins.yml")) as f:
            for line in f:
                if line.startswith(var + ":"):
                    return ladder_gate.digest_of(line.split(":", 1)[1])
    except FileNotFoundError:
        pass  # no pins file: the group pins nothing
    return ""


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
                message=("%s rehearsal: %s on %s is pinned to %s, but %s (%s) rehearsed %s%s. "
                         "Pin the rehearsed digest, or rehearse this one and record it"
                         % (CODE, comp, group, digest, rec["rehearsal"], rec["_path"], want,
                            " (rollback: %s)" % ", ".join(rollback) if rollback else "")))


def _inventories(args):
    out = []
    for i, a in enumerate(args):
        if a in ("-i", "--inventory", "--inventory-file") and i + 1 < len(args):
            out.append(args[i + 1])
        elif a.startswith(("--inventory=", "--inventory-file=")):
            out.append(a.split("=", 1)[1])
        elif a.startswith("-i") and len(a) > 2 and not a.startswith("--"):
            out.append(a[2:])
    return [p for v in out for p in v.split(",") if p]


def _declares(path, groups):
    """The member groups an inventory file names as a group (INI [group] or YAML key)."""
    try:
        with open(path) as f:
            text = f.read()
    except OSError:
        return set()
    return {g for g in groups
            if re.search(r"^\s*\[%s(:\w+)?\]\s*$" % re.escape(g), text, re.M)
            or re.search(r"^\s*%s:\s*$" % re.escape(g), text, re.M)}


def play_decisions(repo, args):
    if any(a in ladder_gate.NON_MUTATING for a in args):
        return []
    pins = ladder_gate.fleet(repo)
    records = load_records(repo, pins)
    if not records:
        return []
    comps = pins.get("components") or {}
    member_of = {m: g for g, spec in (pins.get("goatnets") or {}).items() for m in (spec.get("members") or [])}
    ev = ladder_gate._extra_vars(args)
    groups = []
    for v in list(ev.values()) + ladder_gate._limit_terms(args):
        for t in re.split(r"[:,]", str(v)):
            t = t.strip()
            if t in member_of and t not in groups:
                groups.append(t)
    governed = {g for rec in records for g in rec["goatnets"]}
    if not groups:
        reachable = {m for m, g in member_of.items() if g in governed}
        named = set()
        for inv in _inventories(args):
            named |= _declares(inv, reachable)
        if named:
            return [{"decision": "refuse", "code": CODE, "group": "",
                     "message": ("%s rehearsal: this run names no member group (-l <group> or -e target=<group>), "
                                 "and its inventory declares %s, which a rehearsal record governs. Name the group "
                                 "the run reaches" % (CODE, ", ".join(sorted(named))))}]
        return []
    out = []
    for grp in groups:
        goatnet = member_of[grp]
        for comp, rec in sorted(governing(records, goatnet).items()):
            var = (comps.get(comp) or {}).get("var")
            if not var:
                continue
            digest = ladder_gate.digest_of(str(ev[var])) if var in ev else rendered(repo, grp, var)
            if not digest:
                continue  # this group does not pin the component, so it does not run it
            out.append(decide(rec, comp, goatnet, grp, digest))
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
        ds = play_decisions(repo, rest)
    except RecordError as e:
        print(json.dumps({"decision": "refuse", "code": CODE, "message": "%s rehearsal: %s" % (CODE, e)}))
        return 2
    except (OSError, yaml.YAMLError, TypeError, ValueError, KeyError, AttributeError) as e:
        print(json.dumps({"decision": "refuse", "code": CODE,
                          "message": "%s rehearsal: the gate could not read its inputs (%s: %s)"
                                     % (CODE, type(e).__name__, e)}))
        return 2
    for d in ds:
        print(json.dumps(d))
    return 1 if any(d["decision"] == "refuse" for d in ds) else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
