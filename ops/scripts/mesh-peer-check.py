#!/usr/bin/env python3
"""mesh-peer-check.py: before a run, each mesh inventory line that names its
NetBird peer (netbird_peer_id=, written by standup-mesh-record.py --peer-ids)
is resolved to the peer's live address, and the run is refused when the peer
is gone or its address is no longer the one the line holds: another peer may
hold it now.

  mesh-peer-check.py <inventory file> --peers <file>     the peers as JSON
  mesh-peer-check.py <inventory file> --api <url>        GET <url>/api/peers with the
                                                          token in MESH_PEER_CHECK_TOKEN

The peers are the management API's list: [{"id": ..., "ip": ...}, ...]. A line
without netbird_peer_id is reported and not judged. Never prints a token.

Exit: 0 every named peer holds its line's address; 1 refused; 2 usage or the
peers could not be read.
"""
import argparse
import json
import os
import re
import sys
import urllib.request


def lines(path):
    """(group, host, address, peer id) for each host line that has an address."""
    out, group = [], None
    with open(path, encoding="utf-8") as f:
        for raw in f:
            s = raw.strip()
            if not s or s.startswith(("#", ";")):
                continue
            if s.startswith("["):
                group = s.strip("[]")
                continue
            words = s.split()
            kv = dict(w.split("=", 1) for w in words[1:] if "=" in w)
            addr = kv.get("ansible_host", "").strip("'\"")
            if addr:
                out.append((group, words[0], addr, kv.get("netbird_peer_id", "").strip("'\"")))
    return out


def read_peers(a):
    if a.peers:
        with open(a.peers, encoding="utf-8") as f:
            return json.load(f)
    token = os.environ.get("MESH_PEER_CHECK_TOKEN", "")
    if not token:
        raise RuntimeError("MESH_PEER_CHECK_TOKEN is not set")
    req = urllib.request.Request(a.api.rstrip("/") + "/api/peers", headers={"Authorization": f"Token {token}", "Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=20) as r:
        return json.loads(r.read())


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("inventory")
    src = ap.add_mutually_exclusive_group(required=True)
    src.add_argument("--peers")
    src.add_argument("--api")
    a = ap.parse_args(argv)
    try:
        peers = read_peers(a)
        by_id = {str(p["id"]): str(p.get("ip", "")).split("/")[0] for p in peers}
    except Exception as e:  # noqa: BLE001 — any failure to read is a usage stop, never a pass
        print(f"mesh-peer-check: the live peers could not be read ({type(e).__name__})", file=sys.stderr)
        return 2
    holder = {ip: pid for pid, ip in by_id.items()}
    bad = []
    for group, host, addr, pid in lines(a.inventory):
        if not pid:
            print(f"  {host} [{group}] {addr}: no netbird_peer_id on its line; not judged")
            continue
        if not re.fullmatch(r"[A-Za-z0-9_-]+", pid):
            bad.append(f"{host}: netbird_peer_id {pid!r} is not a peer id")
            continue
        live = by_id.get(pid)
        if live is None:
            bad.append(f"{host}: its peer {pid} is not in the account any more, and {addr} may belong to another")
        elif live != addr:
            other = holder.get(addr)
            bad.append(f"{host}: its peer {pid} is at {live} now, not {addr}" + (f", which peer {other} holds" if other else ""))
        else:
            print(f"  {host} [{group}] {addr}: peer {pid}, live")
    if bad:
        for b in bad:
            print(f"GB-457: {b}. Nothing was run. Record the machine again (join-node phase 10), or remove its line.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
