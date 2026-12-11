#!/usr/bin/env python3
"""writer-interest-check.py — every writer sees the subscribers of its own keys.

A Zenoh client that declares a publisher asks its router which subscribers
match (a subscriber interest). The router forwards those subscriber
declarations to the client only where the client's identity is allowed
`declare_subscriber` at egress. When none arrives, the client concludes that
nobody is listening and stops sending the publisher's puts to the router: every
put after the first is dropped at the client, and the router logs nothing.

So every identity with a write rule (`put` at ingress) must also be allowed
`declare_subscriber` at egress on exactly the keys that rule lets it write, and
on nothing wider. This renders the template in the shapes a goatnet uses,
loads each render through the ACL evaluator (files/acl-evaluate.py) and checks:

  1. for every policy, every write rule in it and every subject it binds:
     `declare_subscriber` egress is allowed on each of the rule's key_exprs;
  2. each `<rule>-interest` companion is exactly `declare_subscriber` egress on
     its write rule's key_exprs, and sits in exactly the policies its write
     rule sits in.

    python3 ops/ansible/roles/goat-zenoh/tests/writer-interest-check.py
    python3 ops/ansible/roles/goat-zenoh/tests/writer-interest-check.py <template>
"""
import hashlib
import importlib.util
import sys
from pathlib import Path

try:
    from jinja2 import Environment, FileSystemLoader
except ImportError:  # pragma: no cover
    print("ERROR: jinja2 required (pip install jinja2)", file=sys.stderr)
    sys.exit(2)

HERE = Path(__file__).resolve().parent
ROLE = HERE.parent
TEMPLATE = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROLE / "templates" / "config.json5.j2"
spec = importlib.util.spec_from_file_location("acl_evaluate", ROLE / "files" / "acl-evaluate.py")
ev = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ev)
sys.path.insert(0, str(HERE / "slot-fragment"))
import slotfragment  # noqa: E402

SALT, POOL = "writer-interest", 8
# Sovereign peerings carry their own -w-interest rules (ADR 1157); they are
# checked by property 1 like every other writer, not by the companion shape.
# A peer router (router-peer-w-federated) is not a client: what subscriber
# declarations it receives is the federation's read scope (router-peer-r-scoped,
# ADR 1020), so it gets no companion here and is checked by property 1 only.
OWN_INTEREST = ("sovereign-", "router-peer-w-federated")


def anchor(k: int) -> str:
    return hashlib.sha256(f"{SALT}:{k}".encode()).hexdigest()[:32]


def render(**overrides) -> str:
    env = Environment(loader=FileSystemLoader(str(TEMPLATE.parent)), trim_blocks=True, lstrip_blocks=True)
    env.filters["hash"] = lambda s, algo="sha256": hashlib.new(algo, str(s).encode()).hexdigest()
    env.filters["bool"] = lambda v: v if isinstance(v, bool) else (
        str(v).strip().lower() in ("true", "yes", "1", "on"))
    base = dict(
        goat_zenoh_listen_host="0.0.0.0", goat_zenoh_listen_port=7447,
        goat_zenoh_rest_port=8000, goat_zenoh_retention_days=7,
        goat_zenoh_audit_retention_days=365,
        goat_zenoh_storage_path="/var/lib/x/rocksdb", goat_zenoh_tls_dir="/etc/x/tls",
        zenoh_seed_vendors=["community"],
        zenoh_identity_model="per-uuid-slot-pool",
        zenoh_slot_pool_size=POOL, zenoh_slot_pool_salt=SALT,
        zenoh_universal_read_cns=["panoscope-trial-peer"],
        zenoh_slot_fragment_content=slotfragment.render(
            [(anchor(k), anchor(k) + ".g1") for k in range(POOL)]),
    )
    base.update(overrides)
    return env.get_template(TEMPLATE.name).render(**base)


SHAPES = {
    "slot pool, defaults": {},
    "slot pool, scoped read": dict(
        zenoh_peer_read_scoped=True,
        zenoh_fabric_wide_read=[{"cn": "panoscope-trial-peer", "owner": "o", "reason": "r"}]),
    "slot pool, partner partition": dict(
        zenoh_partner_read_partition=True,
        zenoh_partner_slot_blocks=[{"lanes": ["REL-ALL"], "from": 6, "to": 7}],
        zenoh_partner_read_lanes={}),
    "slot pool, co-publish and release writers": dict(
        zenoh_copublish_enabled=True,
        zenoh_multipub_topics=["multipub/pool/topic"],
        zenoh_copublish_grants={anchor(1): ["multipub/pool/topic"]},
        zenoh_release_writers={anchor(2): ["REL-ALL"]}),
    "slot pool, founder and carriage": dict(
        zenoh_founder_cn="goat-founder-trial-peer", site_id="zagros",
        zenoh_carriage_core_enabled=True),
    "slot pool, sovereign peering and connect": dict(
        goat_zenoh_connect_endpoints=["tls/192.0.2.10:7447"], zenoh_from_retention_days=7,
        zenoh_sovereign_peerings=[{"sovereign": "anatolia", "release_key_exprs": ["from/zagros/**"],
                                   "republisher_cn": "republisher-trial-peer",
                                   "republisher_release_key_exprs": ["release/REL-ALL/**"]}]),
    "per-vendor": dict(zenoh_identity_model="per-vendor", zenoh_seed_vendors=["community", "caracal"]),
}

fails = 0


def check(cond, msg):
    global fails
    if not cond:
        fails += 1
        print("  FAIL: " + msg)


def is_write(rule):
    return (rule["permission"] == "allow" and "put" in rule["messages"]
            and "ingress" in rule["flows"])


for name, overrides in SHAPES.items():
    print(f"== {name} ==")
    try:
        acl = ev.Acl(render(**overrides))
    except Exception as exc:  # a shape this template version cannot render
        check(False, f"render failed: {exc!r}")
        continue
    writes = 0
    for rule_ids, subject_ids in acl.policies:
        for rid in rule_ids:
            rule = acl.rules.get(rid)
            if not rule or not is_write(rule):
                continue
            writes += 1
            for sid in subject_ids:
                for ke in rule["key_exprs"]:
                    check(acl.decide(sid, "declare_subscriber", "egress", ke) == "allow",
                          f"{sid}: may write `{ke}` ({rid}) but sees no subscriber declaration for it")
            if rid.startswith(OWN_INTEREST):
                continue
            comp = acl.rules.get(rid + "-interest")
            check(comp is not None, f"{rid}: no {rid}-interest companion")
            if comp:
                check(comp["messages"] == ["declare_subscriber"] and comp["flows"] == ["egress"]
                      and comp["permission"] == "allow" and comp["key_exprs"] == rule["key_exprs"],
                      f"{rid}-interest is not exactly declare_subscriber egress on {rule['key_exprs']}")
    for cid, comp in acl.rules.items():
        if not cid.endswith("-interest") or cid.startswith(OWN_INTEREST):
            continue
        wid = cid[: -len("-interest")]
        if wid not in acl.rules:
            continue
        with_w = {i for i, (r, _) in enumerate(acl.policies) if wid in r}
        with_c = {i for i, (r, _) in enumerate(acl.policies) if cid in r}
        check(with_w == with_c, f"{cid} is not bound in exactly the policies {wid} is")
    print(f"  {writes} write-rule bindings checked")

print()
print("PASS" if fails == 0 else f"{fails} CHECK(S) FAILED")
sys.exit(1 if fails else 0)
