#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
#
# test_typed_member.py — a goatnet member that is a target type's group (ADR
# 1257 decision 2) is governed for its type's components alone:
#
#   1. its signed intent records every other component as absent there,
#      declared by the placement, and leaves every other member's cells as the
#      table resolves them;
#   2. only a variable of the table counts as a pin outside pins.yml there,
#      so an obs machine's own stack images are not ungoverned pins; an
#      untyped member is scanned for every pin-shaped key, as before.
#
# goatbuilder's pins.rs renders the same bytes
# (crates/goatbuilder/tests/obs_carries_the_spire_agent_alone.rs).
#
# Runs under pytest (CI) and as a plain script (exit 0 = all pass).

import os
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.normpath(os.path.join(HERE, "..")))

from goat_consistency import intent, resolve  # noqa: E402

D = "@sha256:" + "0" * 64
OBS = "zagros_obs_hosts"
CORE = "zagros_hosts"
PLACEMENT = [("{site_us}_obs_hosts", {"spire-agent"}), ("{site_us}_hosts", set())]
COMPONENTS = {
    "spire": {"var": "spire_server_image", "fleet": "s" + D, "ledger_component": "spire"},
    "spire-agent": {"var": "spire_agent_image", "fleet": "a" + D, "ledger_component": "spire-agent"},
    "zenoh-router": {"var": "zenoh_router_image", "fleet": "z" + D},
}


def body(placement):
    goatnets = {"zagros": {"members": [CORE, OBS]}}
    return intent.build_body("zagros", goatnets, COMPONENTS, {}, {CORE: "zagros", OBS: "zagros"},
                             set(), [], placement=placement)


def cells(b):
    return {c["name"]: c["members"] for c in b["components"]}


def test_a_typed_member_carries_its_types_components_alone():
    got = cells(body(PLACEMENT))
    assert got["spire-agent"][OBS] == {"state": "resolved", "value": "a" + D}
    for name in ("spire", "zenoh-router"):
        assert got[name][OBS] == {"state": "absent", "declared": {
            "scope": OBS, "reason": "placement: zagros_obs_hosts is a target type's group, which "
            "carries spire-agent alone (ops/goatbuilder/targets, ADR 1257 decision 2)"}}, got[name]


def test_an_untyped_member_is_unchanged():
    with_placement, without = cells(body(PLACEMENT)), cells(body(()))
    for name in COMPONENTS:
        assert with_placement[name][CORE] == without[name][CORE] == {
            "state": "resolved", "value": COMPONENTS[name]["fleet"]}


def test_with_no_typed_member_the_body_is_unchanged():
    goatnets = {"zagros": {"members": [CORE]}}
    args = ("zagros", goatnets, COMPONENTS, {}, {CORE: "zagros"}, set(), [])
    assert intent.build_body(*args, placement=PLACEMENT) == intent.build_body(*args)


def scan(placement):
    old = resolve.GROUP_VARS
    with tempfile.TemporaryDirectory() as d:
        for m, text in ((OBS, "obs_blackbox_image: x\nzenoh_router_image: y\n"),
                        (CORE, "obs_blackbox_image: x\n")):
            os.makedirs(os.path.join(d, m))
            with open(os.path.join(d, m, "vars.yml"), "w") as f:
                f.write(text)
        resolve.GROUP_VARS = d
        try:
            return [(m, k) for m, k, _ in resolve.scan_outside_pins(
                {CORE: "zagros", OBS: "zagros"}, placement, resolve.governed_vars(COMPONENTS))]
        finally:
            resolve.GROUP_VARS = old


def test_a_typed_member_is_scanned_for_the_tables_variables_alone():
    assert scan(PLACEMENT) == [(CORE, "obs_blackbox_image"), (OBS, "zenoh_router_image")]


def test_with_no_placement_every_member_is_scanned_for_every_pin_shaped_key():
    assert scan(()) == [(CORE, "obs_blackbox_image"), (OBS, "obs_blackbox_image"),
                        (OBS, "zenoh_router_image")]


if __name__ == "__main__":
    failed = 0
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            try:
                fn()
                print("PASS", name)
            except AssertionError as e:
                failed += 1
                print("FAIL", name, e)
    sys.exit(1 if failed else 0)
