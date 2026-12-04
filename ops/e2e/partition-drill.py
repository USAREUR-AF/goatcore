#!/usr/bin/env python3
"""The partition drill, gate row I5 (docs/design/goatbuilder-v1-gate.md), the
design's gate G4 (docs/design/island-mode-multi-writer.md §8).

On a standing two-site goatnet the drill cuts the sites apart, admits a person
and enrols a machine at each side, heals the link, and checks that the sites
agree. It runs only on a goatnet with every write class open at every site
(§9.4): a person is admitted at a joining site through its id console and
onboard-runner, which a joining site runs only once a class is open (gate row
I3), and a class opens only after it passes gate G3 (gate row I4, GB-475).

    partition-drill.py preflight --vars <goatnet group_vars file> --record DIR [--g3 FILE]

preflight reads the goatnet's `island_write_classes` and the gate G3 record
(default ops/ansible/files/island-write-class-g3.json), touches no host, and
writes DIR/drill.json: the goatcore commit, each drill step with its result,
and the step that stopped the drill. Exit 0 when preflight clears, 3 when it
stops the drill, 2 on a usage error.

The steps after preflight (cut, admit and enrol at each side, heal, agree) are
designed, not built: they run once preflight clears on a goatnet, and are
listed in the record as not run until then."""
import argparse
import json
import subprocess
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
G3_RECORD = ROOT / "ops/ansible/files/island-write-class-g3.json"
EVERY_CLASS = ["1", "2", "3", "4", "5"]
STEPS = ["preflight", "cut", "admit-a", "admit-b", "enrol-a", "enrol-b", "heal", "agree"]


def listed_classes(vars_file):
    doc = yaml.safe_load(Path(vars_file).read_text()) or {}
    return sorted({str(c).strip() for c in doc.get("island_write_classes") or []})


def preflight(vars_file, g3_file):
    """The reason the drill cannot run on this goatnet, or None."""
    listed = listed_classes(vars_file)
    missing = [c for c in EVERY_CLASS if c not in listed]
    if missing:
        return (f"island_write_classes ({vars_file}) does not open class {', '.join(missing)}: the drill admits a person "
                "and enrols a machine at each site while cut off, so it runs only once every write class is open at "
                "every site (docs/design/island-mode-multi-writer.md §9.4)")
    try:
        record = json.loads(Path(g3_file).read_text())
    except FileNotFoundError:
        return f"GB-475: there is no gate G3 record at {g3_file}, so no class can be shown to have passed"
    held = [c for c in EVERY_CLASS if (record.get("passed") or {}).get(c) is not True]
    if held:
        return (f"GB-475: gate G3 has not passed for class {', class '.join(held)} ({g3_file}), so the admin surfaces "
                "refuse to run with it open; `python3 ops/ci/island-g3-record.py --explain` lists what holds each back")
    return None


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    pf = sub.add_parser("preflight", help="check the goatnet can carry the drill; touches no host")
    pf.add_argument("--vars", required=True, help="the goatnet's group_vars file that declares island_write_classes")
    pf.add_argument("--record", required=True, help="directory for drill.json")
    pf.add_argument("--g3", default=str(G3_RECORD), help="the gate G3 record")
    a = ap.parse_args(argv)

    why = preflight(a.vars, a.g3)
    steps = [{"step": "preflight", "result": "ok" if why is None else "stopped", **({"why": why} if why else {})}]
    steps += [{"step": s, "result": "not run"} for s in STEPS[1:]]
    commit = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    rec = Path(a.record)
    rec.mkdir(parents=True, exist_ok=True)
    (rec / "drill.json").write_text(json.dumps({"goatcore": commit, "stopped_at": None if why is None else "preflight",
                                                 "steps": steps}, indent=2) + "\n")
    if why:
        print(f"partition-drill: stopped at preflight: {why}", file=sys.stderr)
        return 3
    print("partition-drill: preflight ok: every write class is open and has passed gate G3", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
