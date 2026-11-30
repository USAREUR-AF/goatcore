#!/usr/bin/env python3
"""mesh-peer-check.py: before a run, each mesh inventory line that names its
NetBird peer (netbird_peer_id=, written by standup-mesh-record.py --peer-ids)
is resolved to the peer's live address, and the run is refused when the peer
is gone or its address is no longer the one the line holds: another peer may
hold it now.

  mesh-peer-check.py <inventory file> --peers <file>     the peers as JSON
  mesh-peer-check.py <inventory file> --api <url>        GET <url>/api/peers with the
                                                          token in MESH_PEER_CHECK_TOKEN
  mesh-peer-check.py <inventory file> --sites [--repo D]  ansible-preflight.sh's form: for
        each site whose lines name peers, GET https://<public_mgmt_fqdn>/api/peers with
        that site's <SITE>_NB_API_TOKEN (group_vars/<site>_hosts); the site of a group is
        its group_vars site_id, else its name without _hosts / _obs_hosts

The peers are the management API's list: [{"id": ..., "ip": ...}, ...]. A line
without netbird_peer_id is reported and not judged. Never prints a token.

Exit: 0 every named peer holds its line's address (or no line names one);
1 refused (a peer gone or moved, or a site's token not set, naming the variable);
2 usage, or the peers could not be read (an unreachable management API is never
a pass).
"""
import argparse
import json
import os
import re
import sys
import urllib.request
from pathlib import Path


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
    return fetch(a.api, token)


def group_site(repo, group):
    gv = Path(repo) / "ops/ansible/group_vars" / group
    for f in sorted(gv.glob("*.yml")) if gv.is_dir() else []:
        m = re.search(r"^site_id:\s*['\"]?([A-Za-z0-9_-]+)", f.read_text(), re.M)
        if m:
            return m.group(1)
    for suffix in ("_obs_hosts", "_hosts"):
        if group.endswith(suffix):
            return group[: -len(suffix)].replace("_", "-")
    return group


def site_api(repo, site):
    gv = Path(repo) / "ops/ansible/group_vars" / (site.replace("-", "_") + "_hosts")
    for f in sorted(gv.glob("*.yml")) if gv.is_dir() else []:
        m = re.search(r"^public_mgmt_fqdn:\s*['\"]?([A-Za-z0-9.-]+)", f.read_text(), re.M)
        if m:
            return "https://" + m.group(1)
    return None


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """The token is never carried to another address: a redirect is an error."""
    def redirect_request(self, *args, **kwargs):
        return None


def fetch(api, token):
    req = urllib.request.Request(api.rstrip("/") + "/api/peers", headers={"Authorization": f"Token {token}", "Accept": "application/json"})
    with urllib.request.build_opener(_NoRedirect).open(req, timeout=20) as r:
        if r.status != 200:
            raise RuntimeError(f"HTTP {r.status}")
        return json.loads(r.read())


def judge(rows, peers):
    by_id = {str(p["id"]): str(p.get("ip", "")).split("/")[0] for p in peers}
    holder = {ip: pid for pid, ip in by_id.items()}
    bad = []
    for group, host, addr, pid in rows:
        if not re.fullmatch(r"[A-Za-z0-9_-]+", pid):
            bad.append(f"{host}: netbird_peer_id {pid!r} is not a peer id")
            continue
        live = by_id.get(pid)
        if live is None:
            bad.append(f"{host}: its peer {pid} is not in the account any more, and {addr} may belong to another; "
                       f"forget it: python3 ops/scripts/forget-peer-records.py --peer-id {pid} --ip {addr}")
        elif live != addr:
            other = holder.get(addr)
            bad.append(f"{host}: its peer {pid} is at {live} now, not {addr}" + (f", which peer {other} holds" if other else ""))
        else:
            print(f"  {host} [{group}] {addr}: peer {pid}, live")
    return bad


def sites_mode(inventory, repo):
    every = lines(inventory)
    named = [r for r in every if r[3]]
    if not named:
        return 0
    # A line with no id yet (enrolled before ids were recorded) is not judged;
    # it is named, so the operator records it again (join-node phase 10).
    for group, host, addr, _ in (r for r in every if not r[3]):
        print(f"mesh-peer-check: WARN — {host} [{group}] {addr} names no NetBird peer, so it is not checked; record it again (join-node phase 10)", file=sys.stderr)
    by_site = {}
    for r in named:
        by_site.setdefault(group_site(repo, r[0]), []).append(r)
    bad = []
    for site, rows in sorted(by_site.items()):
        var = site.upper().replace("-", "_") + "_NB_API_TOKEN"
        token = os.environ.get(var, "")
        if not token:
            print(f"GB-461: {len(rows)} mesh inventory line(s) of {site} name their NetBird peer, and {var} is not set, "
                  f"so the peers cannot be checked before the run. Set {var} (the site's admin token), then run again. Nothing was run.", file=sys.stderr)
            return 1
        api = site_api(repo, site)
        if not api:
            print(f"mesh-peer-check: group_vars/{site.replace('-', '_')}_hosts declares no public_mgmt_fqdn; the peers of {site} cannot be read", file=sys.stderr)
            return 2
        try:
            peers = fetch(api, token)
        except Exception as e:  # noqa: BLE001 — an unreachable API is never a pass
            print(f"mesh-peer-check: the management API of {site} ({api}) did not answer ({type(e).__name__}); "
                  f"the peers cannot be checked, so nothing was run", file=sys.stderr)
            return 2
        bad += judge(rows, peers)
    for b in bad:
        print(f"GB-461: {b}. Nothing was run. Record the machine again (join-node phase 10), or remove its line.", file=sys.stderr)
    return 1 if bad else 0


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("inventory")
    src = ap.add_mutually_exclusive_group(required=True)
    src.add_argument("--peers")
    src.add_argument("--api")
    src.add_argument("--sites", action="store_true")
    ap.add_argument("--repo", default=str(Path(__file__).resolve().parents[2]))
    a = ap.parse_args(argv)
    if a.sites:
        return sites_mode(a.inventory, a.repo)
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
            bad.append(f"{host}: its peer {pid} is not in the account any more, and {addr} may belong to another; "
                       f"forget it: python3 ops/scripts/forget-peer-records.py --peer-id {pid} --ip {addr}")
        elif live != addr:
            other = holder.get(addr)
            bad.append(f"{host}: its peer {pid} is at {live} now, not {addr}" + (f", which peer {other} holds" if other else ""))
        else:
            print(f"  {host} [{group}] {addr}: peer {pid}, live")
    if bad:
        for b in bad:
            print(f"GB-461: {b}. Nothing was run. Record the machine again (join-node phase 10), or remove its line.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
