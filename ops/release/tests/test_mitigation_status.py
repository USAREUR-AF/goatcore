#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# test_mitigation_status.py — `graduate.py status` shows a switch `goatbuilder mitigate`
# threw (ADR 1340 decision 2) until its lift closes the record.
#
# Synthetic records only. Plain python3 + asserts, the convention of
# test_readiness.py. Exit codes: 0 all pass, 1 one or more failed.

import importlib.util
import os
import pathlib
import sys
import tempfile

import yaml

HERE = os.path.dirname(os.path.abspath(__file__))
RELEASE = os.path.normpath(os.path.join(HERE, ".."))
spec = importlib.util.spec_from_file_location("graduate", os.path.join(RELEASE, "graduate.py"))
g = importlib.util.module_from_spec(spec)
spec.loader.exec_module(g)

FAILED = []


def check(name, cond):
    print(("ok   " if cond else "FAIL ") + name)
    if not cond:
        FAILED.append(name)


def record(state, nets, lift=None):
    r = {"schema": "goat-mitigation/v1", "component": "zenoh-router", "switch": "firewall-close",
         "target": "7447/tcp", "reason": "example", "ack": "ada",
         "thrown_at": "2026-12-16T10:00:00Z", "state": state, "goatnets": nets}
    if lift:
        r["lift"] = lift
    return r


with tempfile.TemporaryDirectory() as tmp:
    root = pathlib.Path(tmp)
    saved = (g.REPO, g.MITIGATIONS)
    g.REPO, g.MITIGATIONS = root, root / "ops/release/mitigations"
    try:
        check("no mitigations directory: nothing thrown", g.load_mitigations() == [])
        g.MITIGATIONS.mkdir(parents=True)
        (g.MITIGATIONS / "zenoh-router-20261201T000000Z.yaml").write_text(yaml.safe_dump(
            record("lifted", {"zagros": {"verified_at": "x", "lifted_at": "y"}})))
        (g.MITIGATIONS / "zenoh-router-20261216T100000Z.yaml").write_text(yaml.safe_dump(
            record("partial", {"zagros": {"verified_at": "2026-12-16T10:02:00Z"},
                               "zagros_b": {"verified_at": None, "not_mitigated": "not confirmed on core-c"}})))
        (g.MITIGATIONS / "broken.yaml").write_text("component: [\n")
        thrown = g.load_mitigations()
        check("a lifted record is not shown", all(r.get("state") != "lifted" for r in thrown))
        check("the open record and the unreadable one are shown", len(thrown) == 2)
        lines = g.thrown_switch_lines(thrown)
        check("an unreadable record is named, not dropped",
              any("broken.yaml: unreadable" in line for line in lines))
        line = next(line for line in lines if "zenoh-router:" in line)
        check("the open switch names its state, since when, and the goatnet not verified",
              "firewall-close (7447/tcp) partial since 2026-12-16T10:00:00Z; not verified on zagros_b" in line)
        check("the line points at the record file",
              "ops/release/mitigations/zenoh-router-20261216T100000Z.yaml" in line)
        lifting = g.thrown_switch_lines([dict(record(
            "thrown", {"zagros": {"verified_at": "a", "lifted_at": "b"}, "zagros_b": {"verified_at": "c"}},
            lift={"reason": "fixed", "ack": "ada", "started_at": "d"}),
            _path=g.MITIGATIONS / "x.yaml")])
        check("a lift under way names the goatnet not lifted yet",
              "lifting since" in lifting[0] and "not lifted on zagros_b" in lifting[0])
    finally:
        g.REPO, g.MITIGATIONS = saved

print(f"\n{'FAILED: ' + ', '.join(FAILED) if FAILED else 'all passed'}")
sys.exit(1 if FAILED else 0)
