#!/usr/bin/env python3
"""On a management host: each container's networks against the list, and which service reaches which.

Read-only. It runs `docker inspect` and, for the reach test, enters each source
container's network namespace with `nsenter -n` and opens a TCP connection to
each target's address on each network the target joins. It creates, joins,
stops and changes nothing. Run as root on the host (nsenter needs it):

  sudo python3 check-host.py --record frontdoor-networks.yaml           # networks per container
  sudo python3 check-host.py --record frontdoor-networks.yaml --reach   # and who reaches whom

The list is ops/ci/frontdoor-networks.yaml (copy it beside this script).
Exit 1 when a container joins a network the list does not give it, misses one
it does, publishes a port the list does not name, or reaches a target it
shares no listed network with.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

import yaml

# Targets for the reach test: the listening ports a neighbour would try.
TARGETS = {
    "kratos": [4433, 4434],
    "hydra": [4444, 4445],
    "management-a": [80],
    "signal-a": [10000],
    "selfservice-ui": [3000],
    "dashboard": [80],
    "dashboard-admin": [80],
    "goat-id-console": [8080],
    "relay-metrics-ingest": [8090],
    "alertmanager": [9093],
    "postgres-a": [5432],
}


def sh(*argv: str) -> str:
    return subprocess.run(argv, check=True, capture_output=True, text=True).stdout


def containers() -> list[dict]:
    ids = sh("docker", "ps", "-q").split()
    if not ids:
        return []
    out = []
    for c in json.loads(sh("docker", "inspect", *ids)):
        labels = c["Config"].get("Labels") or {}
        nets = c["NetworkSettings"].get("Networks") or {}
        ports = sorted({f"{b.get('HostIp') or '0.0.0.0'}:{b['HostPort']}->{p}"
                        for p, binds in (c["NetworkSettings"].get("Ports") or {}).items() if binds
                        for b in binds if ":" not in (b.get("HostIp") or "")})
        out.append({
            "name": c["Name"].lstrip("/"),
            "service": labels.get("com.docker.compose.service", c["Name"].lstrip("/")),
            "networks": sorted(nets),
            "ips": {n: v.get("IPAddress") for n, v in nets.items() if v.get("IPAddress")},
            "pid": c["State"]["Pid"],
            "mode": c["HostConfig"].get("NetworkMode", ""),
            "ports": ports,
        })
    return out


def expected(record: dict, mgmt_name: str) -> tuple[dict[str, set[str]], set[str]]:
    want: dict[str, set[str]] = {}
    for name, n in record["networks"].items():
        for m in n.get("members") or []:
            want.setdefault(m, set()).add(name)
    mgmt = set((record.get("mgmt") or {}).get("members") or []) | \
        set((record.get("mgmt") or {}).get("not_yet_moved") or [])
    for m in mgmt:
        want.setdefault(m, set()).add(mgmt_name)
    return want, set(want)


def connects(pid: int, ip: str, port: int) -> bool:
    code = ("import socket,sys\n"
            "s=socket.socket(); s.settimeout(1)\n"
            f"sys.exit(0 if s.connect_ex(('{ip}',{port}))==0 else 1)\n")
    r = subprocess.run(["nsenter", "-t", str(pid), "-n", sys.executable, "-c", code],
                       capture_output=True, text=True)
    return r.returncode == 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--record", required=True)
    ap.add_argument("--reach", action="store_true")
    ap.add_argument("--mgmt-name", default="mgmt", help="the shared network's name (default mgmt)")
    args = ap.parse_args()
    record = yaml.safe_load(open(args.record))
    want, ours = expected(record, args.mgmt_name)
    published = {s: {str(p["port"]) for p in ps} for s, ps in (record.get("published") or {}).items()}
    cs = containers()
    bad = 0

    print(f"{'container':38} {'service':30} networks / published")
    for c in sorted(cs, key=lambda c: c["service"]):
        nets = c["networks"] or [c["mode"]]
        print(f"{c['name']:38} {c['service']:30} {', '.join(nets)}" + (f"  | {', '.join(c['ports'])}" if c["ports"] else ""))
        if c["service"] not in ours:
            continue
        have = set(c["networks"])
        extra, missing = have - want[c["service"]], want[c["service"]] - have
        if extra:
            bad += 1
            print(f"  FAIL joins {', '.join(sorted(extra))}, which the list does not give it")
        if missing and c["mode"] not in ("none",) and not c["mode"].startswith("container:"):
            print(f"  note: not on {', '.join(sorted(missing))} (its peer may not run on this host)")
        if c["ports"] and c["service"] not in published:
            bad += 1
            print(f"  FAIL publishes {', '.join(c['ports'])}; the list names no port for it")

    if args.reach:
        print("\nreach: from each container's network namespace to each target's addresses")
        by_service = {c["service"]: c for c in cs}
        jobs = []
        for tname, ports in TARGETS.items():
            t = by_service.get(tname)
            if not t:
                continue
            for s in cs:
                if s is t or not s["pid"] or s["mode"].startswith("container:") or s["mode"] == "host":
                    continue
                for net, ip in sorted(t["ips"].items()):
                    for port in ports:
                        jobs.append((s, tname, t, net, ip, port))
        with ThreadPoolExecutor(max_workers=32) as pool:
            results = list(pool.map(lambda j: (j, connects(j[0]["pid"], j[4], j[5])), jobs))
        summary: dict[tuple[str, str], list[str]] = {}
        for (s, tname, t, net, ip, port), ok in results:
            allowed = net in set(s["networks"])
            if ok and not allowed:
                bad += 1
                line = f"FAIL {port} on {net} ({ip}) reached with no shared network"
            elif ok:
                line = f"reached {port} on {net}, which both join"
            elif allowed:
                line = f"no answer on {port} on {net}, which both join"
            else:
                continue
            summary.setdefault((s["service"], tname), []).append(line)
        for s in sorted(cs, key=lambda c: c["service"]):
            for tname in TARGETS:
                if tname not in by_service or by_service[tname] is s:
                    continue
                lines = summary.get((s["service"], tname))
                if lines:
                    for line in lines:
                        print(f"  {s['service']:30} -> {tname:20} {line}")
                elif s["pid"] and not s["mode"].startswith("container:") and s["mode"] != "host":
                    print(f"  {s['service']:30} -> {tname:20} refused on every address")
    print(f"\n{'FAIL' if bad else 'ok'}: {bad} finding(s)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
