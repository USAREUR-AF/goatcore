#!/usr/bin/env python3
"""spire-mesh-rule-check.py: does the live NetBird policy limit a site's mesh
attestation path as ADR 1164 requires? (GB-491)

A site may publish its SPIRE server's attestation port on the server's mesh
address (spire_server_bind_on_mesh) for a network-jump machine that shares no
LAN with it. join-node runs this check against the LIVE policy, before the
machine attests, and passes only when:

  (a) an enabled accept rule has, as sources, this site's network-jump peers
      alone, and as destination this site's SPIRE server peer alone; no rule
      that reaches the server on the port names the program-wide NETWORK-JUMP
      or INFRA group; and no other peer reaches the server on the port;
  (b) that rule is tcp, the port alone (no other port, no range), and one-way;
      and no rule reaches toward a network-jump peer (GB-431 stands).

    spire-mesh-rule-check.py SITE --url https://<mgmt> --token-env VAR
        --jump-ip <mesh ip> [--jump-ip ...] --server-ip <mesh ip> [--port 8081]

Peers are matched by their mesh address. Read-only: three GETs (/api/peers,
/api/groups, /api/policies). The token is read from the environment variable
named by --token-env; it is never an argument and never printed.

Exit 0 = the rule is as required, 1 = it is not (GB-491), 2 = could not decide
(no token, an API error, an address no peer holds).
"""
from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
PROGRAM_WIDE = {"NETWORK-JUMP", "INFRA"}


def _tls_context(site: str):
    """The system store, plus the goatnet's own root when the checkout holds it
    (as netbird-policy-posture.py). Verification is never turned off."""
    import ssl
    ctx = ssl.create_default_context()
    ca = REPO / "ops/enrollment/ca" / site / "root-cert.pem"
    if ca.is_file():
        ctx.load_verify_locations(cafile=str(ca))
    return ctx


def get(url: str, token: str, site: str = ""):
    req = urllib.request.Request(url, headers={"Authorization": f"Token {token}",
                                               "Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=30, context=_tls_context(site)) as r:
        return json.load(r)


def _id(x):
    return x.get("id") if isinstance(x, dict) else x


def _covers(r: dict, port: int) -> bool:
    """Whether the rule admits tcp to `port`."""
    proto = (r.get("protocol") or "all").lower()
    if proto not in ("tcp", "all"):
        return False
    ports = [str(p) for p in (r.get("ports") or [])]
    ranges = r.get("port_ranges") or []
    if not ports and not ranges:
        return True
    if str(port) in ports:
        return True
    return any(int(g.get("start", 0)) <= port <= int(g.get("end", 0)) for g in ranges)


def judge(peers, groups, policies, jump_ips, server_ip, port=8081) -> list[str]:
    """The problems with the live policy; empty when the path is as required."""
    ip_of = {p["id"]: p.get("ip", "") for p in peers}
    group = {g["id"]: g for g in groups}

    def ips(refs, resource=None):
        out = set()
        for ref in refs or []:
            g = group.get(_id(ref))
            if g is not None:
                out |= {ip_of.get(_id(p), "") for p in g.get("peers") or []}
        if resource and resource.get("type") == "peer":
            out.add(ip_of.get(resource.get("id"), ""))
        return out - {""}

    def names(refs):
        return {group[_id(ref)]["name"] for ref in refs or [] if _id(ref) in group}

    jump = set(jump_ips)
    problems, good = [], []
    for pol in policies:
        if not pol.get("enabled"):
            continue
        for r in pol.get("rules") or []:
            if not r.get("enabled") or r.get("action") != "accept":
                continue
            where = f"rule '{r.get('name', '')}' of policy '{pol.get('name', '')}'"
            src = ips(r.get("sources"), r.get("sourceResource"))
            dst = ips(r.get("destinations"), r.get("destinationResource"))
            both = src | dst if r.get("bidirectional") else dst
            # (b) nothing reaches toward a network-jump peer.
            toward = sorted(both & jump)
            if toward:
                problems.append(f"{where} reaches toward the network-jump peer(s) {', '.join(toward)}; "
                                "nothing may reach NETWORK-JUMP (GB-431)")
            reach_server = server_ip in (src | dst if r.get("bidirectional") else dst)
            if not (reach_server and _covers(r, port)):
                continue
            # (a) whatever reaches the server's port is scoped to this site.
            wide = sorted((names(r.get("sources")) | names(r.get("destinations"))) & PROGRAM_WIDE)
            if wide:
                problems.append(f"{where} names the program-wide group(s) {', '.join(wide)}; the rule is "
                                "scoped to this site's network-jump and SPIRE server peers")
            others = sorted((src | (dst if r.get("bidirectional") else set())) - jump - {server_ip})
            if others:
                problems.append(f"{where} lets {', '.join(others)}, not this site's network-jump peers, "
                                f"reach the SPIRE server {server_ip} on tcp {port}")
            if src and src <= jump and dst == {server_ip} and not wide:
                if r.get("bidirectional"):
                    problems.append(f"{where} is bidirectional; the attestation rule is one-way")
                elif (r.get("protocol") or "").lower() != "tcp" or [str(p) for p in r.get("ports") or []] != [str(port)] \
                        or r.get("port_ranges"):
                    problems.append(f"{where} must admit tcp {port} alone (no other port, no range, no other protocol)")
                else:
                    good.append(where)
            elif src and src <= jump and not wide and dst != {server_ip}:
                extra = sorted(dst - {server_ip})
                problems.append(f"{where} reaches {', '.join(extra)} beside the SPIRE server {server_ip}; "
                                "its destination is the server peer alone")
    if not good and not problems:
        problems.append(f"no enabled rule admits this site's network-jump peers ({', '.join(sorted(jump))}) "
                        f"to the SPIRE server {server_ip} on tcp {port}, one-way")
    elif not good:
        problems.append(f"no enabled rule admits this site's network-jump peers ({', '.join(sorted(jump))}) "
                        f"to the SPIRE server {server_ip} on tcp {port} alone, one-way")
    return problems


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("site")
    ap.add_argument("--url", required=True, help="the management API base, https://<mgmt>")
    ap.add_argument("--token-env", required=True, help="the environment variable holding the API token")
    ap.add_argument("--jump-ip", action="append", required=True, help="a network-jump machine's mesh address")
    ap.add_argument("--server-ip", required=True, help="the SPIRE server's mesh address")
    ap.add_argument("--port", type=int, default=8081)
    a = ap.parse_args()
    head = f"GB-491: {a.site}'s mesh attestation path"
    token = os.environ.get(a.token_env, "")
    if not token:
        print(f"{head}: undecided, ${a.token_env} is empty; nothing was read", file=sys.stderr)
        return 2
    base = a.url.rstrip("/")
    try:
        peers = get(f"{base}/api/peers", token, a.site)
        groups = get(f"{base}/api/groups", token, a.site)
        policies = get(f"{base}/api/policies", token, a.site)
    except Exception as e:  # noqa: BLE001 - any read failure is undecided, not clean
        print(f"{head}: undecided, reading {base} failed: {type(e).__name__}", file=sys.stderr)
        return 2
    held = {p.get("ip") for p in peers}
    missing = [ip for ip in [*a.jump_ip, a.server_ip] if ip not in held]
    if missing:
        print(f"{head}: undecided, no NetBird peer holds {', '.join(missing)}", file=sys.stderr)
        return 2
    problems = judge(peers, groups, policies, a.jump_ip, a.server_ip, a.port)
    if problems:
        print(f"{head} is not limited as ADR 1164 requires:", file=sys.stderr)
        for p in problems:
            print(f"  - {p}", file=sys.stderr)
        print("Declare the one-way rule from this site's network-jump group to its SPIRE server peer, tcp "
              f"{a.port} alone, in ops/warrant/rule-intents/, apply it, and remove any rule named above; "
              "or turn spire_server_bind_on_mesh off and declare a LAN address.", file=sys.stderr)
        return 1
    print(f"{a.site}: the mesh attestation path is one rule, this site's network-jump peers to "
          f"{a.server_ip} on tcp {a.port}, one-way; nothing else reaches it")
    return 0


if __name__ == "__main__":
    sys.exit(main())
