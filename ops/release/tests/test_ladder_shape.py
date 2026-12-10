#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# test_ladder_shape.py — graduate.py refuses a malformed ladder, an unknown
# gate id and a record that is not a mapping, and graduates only on a tree its
# own `check` passes (release-graduation.md §4 and §6). The refusals are the
# lines goatbuilder promote prints for the same input (promote.rs driver tests).
#
# Plain python3 + asserts, no pytest — the ops/release/tests convention.
# Exit codes: 0 all pass, 1 one or more failed.

import argparse
import contextlib
import importlib.util
import io
import os
import pathlib
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
RELEASE = os.path.normpath(os.path.join(HERE, ".."))

spec = importlib.util.spec_from_file_location("graduate", os.path.join(RELEASE, "graduate.py"))
g = importlib.util.module_from_spec(spec)
spec.loader.exec_module(g)

OLD = "r@sha256:" + "a" * 64
NEW = "r@sha256:" + "b" * 64
RUNGS = ("rungs:\n  - {name: dev, goatnet: zagros_dev, status: live, role: r}\n"
         "  - {name: preprod, goatnet: zagros, status: live}\n"
         "  - {name: prod, goatnet: zagros_prod, status: live}\n")
PROD_HOP = ("hops:\n  - from: preprod\n    to: prod\n    status: live\n    gates:\n"
            "      - id: candidate-record\n      - {id: soak, min_days: 1}\n"
            "      - validation-evidence\n      - id: operator-ack\n")
RECORD = "ops/release/records/comp/20260901-bbbbbbbbbbbb.yaml"

failed = 0


def check(name, ok, detail=""):
    global failed
    print(f"  {'ok  ' if ok else 'FAIL'} {name}")
    if not ok:
        failed += 1
        print(f"       {detail}")


def ready_tree(hops):
    """One candidate on preprod, every gate met but the ack, `check` clean."""
    root = pathlib.Path(tempfile.mkdtemp())
    (root / "ops/release/records/comp").mkdir(parents=True)
    (root / "ops/pins").mkdir(parents=True)
    (root / "ops/release/ladder.yaml").write_text(RUNGS + hops)
    (root / "ops/pins/fleet-pins.yaml").write_text(
        "goatnets:\n  zagros_dev: {members: [m1]}\n  zagros: {members: [m2]}\n"
        "  zagros_prod: {members: [m3]}\ncomponents:\n  comp:\n    var: comp_image\n"
        f"    fleet: \"{OLD}\"\n    deviations:\n      zagros:\n        value: \"{NEW}\"\n"
        "        reason: rc\n")
    (root / RECORD).write_text(
        f"component: comp\nclass: ladder\ncandidate_ref: '{NEW}'\nprevious_fleet_ref: '{OLD}'\n"
        "state: candidate\nopened: '2026-09-01'\nevidence:\n  validation: rows PASS\n"
        "  preprod_convergence: console\n")
    g.REPO = root
    g.LADDER = root / "ops/release/ladder.yaml"
    g.PINS = root / "ops/pins/fleet-pins.yaml"
    g.RECORDS = root / "ops/release/records"
    g.SETS = root / "ops/release/sets"
    return root


def run(fn, **kw):
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        try:
            rc = fn(argparse.Namespace(**kw))
        except SystemExit as e:
            rc = e.code
    return rc, out.getvalue() + err.getvalue()


def graduate():
    return run(g.cmd_graduate, component="comp", ack="A Person", override_runtime_health=None)


saved = (g.REPO, g.LADDER, g.PINS, g.RECORDS, g.SETS)

print("a well-formed ladder")
root = ready_tree(PROD_HOP)
rc, text = run(g.cmd_check)
check("check passes", rc == 0, text)
rc, text = graduate()
check("the candidate graduates", rc == 0 and "record graduated: " in text, text)
shutil.rmtree(root)

print("a misspelled key")
root = ready_tree(PROD_HOP.replace("    gates:", "    gats:"))
rc, text = run(g.cmd_check)
check("check refuses `gats:` by name and place", rc == 1 and
      "C1 FAIL: ladder.yaml unreadable: ladder.yaml hops[0] (preprod->prod): unknown field `gats`, "
      "expected one of `from`, `to`, `status`, `gates`" in text, text)
rc, text = graduate()
check("graduate refuses it and marks nothing", rc == 1 and "record graduated" not in text, text)
shutil.rmtree(root)
for frm, to, field in (("rungs:\n", "rungz:\n", "`rungz`"),
                       ("status: live, role: r", "staus: live, role: r", "`staus`"),
                       ("{id: soak, min_days: 1}", "{id: soak, min_day: 1}", "`min_day`")):
    root = ready_tree(PROD_HOP)
    p = root / "ops/release/ladder.yaml"
    p.write_text(p.read_text().replace(frm, to, 1))
    problem = g.ladder_problem(g.load_yaml(p))
    check(f"{field} is refused", problem is not None and f"unknown field {field}" in problem, problem)
    shutil.rmtree(root)

print("an unknown gate id")
root = ready_tree(PROD_HOP.replace("{id: soak,", "{id: sok,"))
rc, text = graduate()
check("refused when the ladder loads", rc == 1 and
      "ladder.yaml hops[0] (preprod->prod) gates[1]: unknown gate id 'sok'" in text, text)
shutil.rmtree(root)
rc, text = run(lambda _a: g.gate_failures({}, {"from": "preprod", "to": "prod",
                                               "gates": [{"id": "sok"}]}, None))
check("gate_failures refuses one it is handed", rc == 1 and
      "unknown gate id 'sok' on hop preprod->prod" in text, text)

print("a record that is not a mapping")
root = ready_tree(PROD_HOP)
(root / "ops/release/records/comp/20260902-cccccccccccc.yaml").write_text(
    "- component: comp\n- state: candidate\n")
rc, text = run(g.cmd_check)
check("C2 names it", rc == 1 and
      "C2: ops/release/records/comp/20260902-cccccccccccc.yaml unparseable: "
      "not a YAML mapping of fields" in text, text)
shutil.rmtree(root)

print("graduate runs check")
root = ready_tree(PROD_HOP)
(root / "ops/release/records/comp/20260801-aaaaaaaaaaaa.yaml").write_text(
    f"component: comp\nclass: ladder\ncandidate_ref: 'r@sha256:{'c' * 64}'\n"
    "state: candidate\nopened: '2026-08-01'\n")
rc, text = graduate()
check("graduate refuses a tree check refuses, on the check's lines", rc == 1 and
      "graduate: REFUSING — `graduate.py check` fails on this tree (1 failure(s))" in text
      and "  C6: ops/release/records/comp/20260801-aaaaaaaaaaaa.yaml is open" in text, text)
check("... and the record is still a candidate",
      "state: candidate" in (root / RECORD).read_text())
shutil.rmtree(root)

g.REPO, g.LADDER, g.PINS, g.RECORDS, g.SETS = saved
print(f"\n{'all passed' if not failed else f'{failed} failed'}")
sys.exit(1 if failed else 0)
