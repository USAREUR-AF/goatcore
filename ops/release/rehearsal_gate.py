#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# rehearsal_gate.py — a play deploys a rehearsed component only at a digest its
# latest passing lab rehearsal tested (error GB-397).
#
# A deployment that rehearses a change in the lab before a goatnet takes it
# records the exact image digests the rehearsal ran, one file per rehearsal, in
# ops/release/rehearsals/<name>.yaml of its overlay:
#
#   rehearsal: enc-wave1            # the change rehearsed; several files may share it
#   result: pass                    # only a passing record gates; fail and retired are ignored
#   recorded: "2026-12-10"          # the newest passing record per component wins
#   goatnets: [zagros_dev]          # fleet-pins goatnets the record governs
#   components:
#     app:
#       digest: sha256:...          # the digest the rehearsal deployed and probed
#       rollback: [sha256:...]      # digests the rehearsal rolled back to (allowed too)
#       evidence: "job name, steps" # what tested it; read by people, not by the gate
#
# Before a play deploys a fleet component to a member group of a governed
# goatnet, the digest it would deploy (the group's rendered pins.yml value, or
# an -e override of the component's image variable) must be the record's digest
# or one of its rollback digests. Any other digest is refused, each mismatch
# named with the rendered and the rehearsed digest. A component no passing
# record names, a goatnet no record governs, and a tree with no rehearsals
# directory are not judged. Listing and check-only runs are not judged.
#
# Usage:
#   rehearsal_gate.py play --repo R -- <ansible-playbook args>
#     exit 0 pass, 1 refused, 2 a record cannot be read. One JSON object per
#     decision on stdout.

import json
import os
import sys

try:
    import yaml
except ImportError:  # pragma: no cover - the deploy toolchain installs PyYAML
    sys.exit("rehearsal_gate.py needs PyYAML")

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ladder_gate  # noqa: E402  (shares the play parsing with the ladder gate)

CODE = "GB-397"
RECORDS = "ops/release/rehearsals"


class RecordError(Exception):
    pass


def _digest(ref):
    return ladder_gate.digest_of(str(ref or ""))


def load_records(repo):
    d = os.path.join(repo, RECORDS)
    if not os.path.isdir(d):
        return []
    out = []
    for name in sorted(os.listdir(d)):
        if not name.endswith((".yaml", ".yml")):
            continue
        path = os.path.join(RECORDS, name)
        try:
            with open(os.path.join(repo, path)) as f:
                rec = yaml.safe_load(f) or {}
        except yaml.YAMLError as e:
            raise RecordError("%s: not YAML (%s)" % (path, e))
        if not isinstance(rec, dict):
            raise RecordError("%s: not a mapping" % path)
        if rec.get("result") != "pass":
            continue
        for key in ("rehearsal", "recorded", "goatnets", "components"):
            if not rec.get(key):
                raise RecordError("%s: a passing record needs %s" % (path, key))
        for comp, spec in (rec.get("components") or {}).items():
            if not isinstance(spec, dict) or not str(spec.get("digest", "")).startswith("sha256:"):
                raise RecordError("%s: component %s needs digest: sha256:..." % (path, comp))
        rec["_path"] = path
        out.append(rec)
    return out


def governing(records, comp, goatnet):
    """The newest passing record that names the component and governs the goatnet."""
    best = None
    for rec in records:
        if goatnet not in (rec.get("goatnets") or []) or comp not in rec["components"]:
            continue
        key = (str(rec["recorded"]), rec["_path"])
        if best is None or key > (str(best["recorded"]), best["_path"]):
            best = rec
    return best


def _short(d):
    return d.split(":", 1)[-1][:12] if d else "(none)"


def decide(rec, comp, goatnet, group, digest):
    spec = rec["components"][comp]
    want = _digest(spec["digest"])
    rollback = [_digest(r) for r in (spec.get("rollback") or [])]
    base = {"component": comp, "goatnet": goatnet, "group": group, "digest": digest,
            "rehearsed": want, "record": rec["_path"], "code": CODE}
    if digest == want:
        return dict(base, decision="pass", message="rehearsal: %s %s is the digest %s rehearsed (%s)"
                    % (comp, _short(digest), rec["rehearsal"], rec["_path"]))
    if digest in rollback:
        return dict(base, decision="pass", message="rehearsal: %s %s is the digest %s rolled back to (%s)"
                    % (comp, _short(digest), rec["rehearsal"], rec["_path"]))
    return dict(base, decision="refuse",
                message=("%s rehearsal: %s on %s would deploy %s, but %s (%s) rehearsed %s%s. "
                         "Render the rehearsed digest, or rehearse this one and record it"
                         % (CODE, comp, group, digest or "no pin (none rendered)", rec["rehearsal"], rec["_path"], want,
                            " (rollback: %s)" % ", ".join(rollback) if rollback else "")))


def play_decisions(repo, args):
    if any(a in ladder_gate.NON_MUTATING for a in args):
        return []
    records = load_records(repo)
    if not records:
        return []
    play = ladder_gate._playbook(args)
    if not play:
        return []
    pins = ladder_gate.fleet(repo)
    comps = pins.get("components") or {}
    member_of = {m: g for g, spec in (pins.get("goatnets") or {}).items() for m in (spec.get("members") or [])}
    ev = ladder_gate._extra_vars(args)
    groups = []
    for v in list(ev.values()) + ladder_gate._limit_terms(args):
        for t in str(v).replace(",", ":").split(":"):
            t = t.strip()
            if t in member_of and t not in groups:
                groups.append(t)
    def plays(name, c):
        return {c.get("deploy_playbook"), "%s-deploy.yml" % (c.get("ledger_component") or name),
                "%s-deploy.yml" % name, "%s.yml" % name}

    direct = {name for name, c in comps.items() if play in plays(name, c)}
    out = []
    for name, c in comps.items():
        # A component coupled with one this play deploys moves with it (the
        # spire play lays down the server and the agent), so it is judged too.
        coupled = set(c.get("coupled_with") or []) & direct
        if (name not in direct and not coupled) or not c.get("var"):
            continue
        for grp in groups:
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
                    pass  # no pins file: digest stays empty and is refused below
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
        ds = play_decisions(repo, rest)
    except RecordError as e:
        print(json.dumps({"decision": "refuse", "code": CODE, "message": "%s rehearsal: %s" % (CODE, e)}))
        return 2
    for d in ds:
        print(json.dumps(d))
    return 1 if any(d["decision"] == "refuse" for d in ds) else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
