#!/usr/bin/env python3
"""mesh-peer-check.py: before a run, each mesh inventory line that names its
NetBird peer (netbird_peer_id=, written by standup-mesh-record.py --peer-ids)
is resolved to the peer's live address, and the run is refused when the peer
is gone or its address is no longer the one the line holds: another peer may
hold it now.

  mesh-peer-check.py <inventory file> --peers <file>     the peers as JSON
  mesh-peer-check.py <inventory file> --api <url>        GET <url>/api/peers with the
                                                          token in MESH_PEER_CHECK_TOKEN
  mesh-peer-check.py <inventory file> --sites [--repo D] [--limit P] [--offline]
        ansible-preflight.sh's form: for each site whose lines name peers, GET
        https://<public_mgmt_fqdn>/api/peers with that site's <SITE>_NB_API_TOKEN
        (group_vars/<site>_hosts); the site of a group is its group_vars site_id, else
        its name without _hosts / _obs_hosts. --limit takes the play's --limit: only the
        lines it names are judged (a pattern this cannot resolve judges every line).
        Each answer is kept as the site's last peer map in the state directory.
        --offline (or GOAT_DEPLOY_OFFLINE=1), an islanded site: no API is called; the
        lines are judged against each site's last peer map, with a warning, and a site
        with none is run on the host-key pin alone, with a warning.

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
import time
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


def judge(rows, peers, last_map_at=None):
    """The lines whose peer is gone or moved. Against a last peer map (an
    islanded run, last_map_at its time), a peer the map does not hold may have
    been recorded after it: that is a warning, and only an address the map gives
    another peer is refused."""
    by_id = {str(p["id"]): str(p.get("ip", "")).split("/")[0] for p in peers}
    holder = {ip: pid for pid, ip in by_id.items()}
    bad = []
    for group, host, addr, pid in rows:
        if not re.fullmatch(r"[A-Za-z0-9_-]+", pid):
            bad.append(f"{host}: netbird_peer_id {pid!r} is not a peer id")
            continue
        live = by_id.get(pid)
        if live is None and last_map_at is not None:
            other = holder.get(addr)
            if other:
                bad.append(f"{host}: its peer {pid} is not in the last peer map (from {last_map_at}), and {addr} is peer {other}'s there")
            else:
                print(f"mesh-peer-check: WARN — {host} [{group}] {addr}: peer {pid} is not in the last peer map (from {last_map_at}); "
                      f"it may have been recorded since, so it is run on the host-key pin alone", file=sys.stderr)
        elif live is None:
            bad.append(f"{host}: its peer {pid} is not in the account any more, and {addr} may belong to another; "
                       f"forget it: python3 ops/scripts/forget-peer-records.py --peer-id {pid} --ip {addr}")
        elif live != addr:
            other = holder.get(addr)
            bad.append(f"{host}: its peer {pid} is at {live} now, not {addr}" + (f", which peer {other} holds" if other else ""))
        else:
            print(f"  {host} [{group}] {addr}: peer {pid}, live")
    return bad


def limited(rows, limit):
    """The rows an Ansible --limit pattern names. Hosts and the inventory's own
    sections are matched (fnmatch); a pattern this cannot resolve (a file, a
    regex, or a name no row has, such as a parent group) keeps every row, so a
    limit never makes the check judge less than the run reaches."""
    import fnmatch
    if not limit:
        return rows
    if limit.startswith("@") or "~" in limit:
        return rows
    toks = [t for t in re.split(r"[,:]", limit) if t]
    pos = [t for t in toks if not t.startswith(("!", "&"))]
    inter = [t[1:] for t in toks if t.startswith("&")]
    neg = [t[1:] for t in toks if t.startswith("!")]

    def hit(r, pat):
        return pat == "all" or fnmatch.fnmatchcase(r[1], pat) or fnmatch.fnmatchcase(r[0] or "", pat)
    if any(not any(hit(r, p) for r in rows) for p in pos + inter):
        return rows
    out = [r for r in rows if (not pos or any(hit(r, p) for p in pos)) and all(hit(r, p) for p in inter)]
    return [r for r in out if not any(hit(r, p) for p in neg)]


def map_path(repo, site):
    sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
    import standup_written
    return standup_written.state_dir(repo) / "mesh-peer-map" / f"{site}.json"


def keep_map(repo, site, peers):
    """The site's peers as the API answered, for an islanded run later."""
    try:
        f = map_path(repo, site)
        f.parent.mkdir(parents=True, exist_ok=True)
        doc = {"at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
               "peers": [{"id": str(p["id"]), "ip": str(p.get("ip", ""))} for p in peers]}
        tmp = f.with_name(f.name + ".tmp")
        tmp.write_text(json.dumps(doc, indent=1) + "\n")
        os.replace(tmp, f)
    except (OSError, KeyError, TypeError):
        pass  # the map is an aid to an islanded run, never a reason to stop this one


def last_map(repo, site):
    try:
        doc = json.loads(map_path(repo, site).read_text())
        return doc["at"], doc["peers"]
    except (OSError, ValueError, KeyError, TypeError):
        return None, None


def sites_mode(inventory, repo, limit=None, offline=False):
    every = limited(lines(inventory), limit)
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
        if offline:
            # Islanded: the pin is the defence; the last peer map, when there is
            # one, is a second layer. The run is not stopped for want of the API.
            at, peers = last_map(repo, site)
            if peers is None:
                print(f"mesh-peer-check: WARN — islanded run: {site} has no last peer map, so its {len(rows)} line(s) are run on the host-key pin alone", file=sys.stderr)
                continue
            print(f"mesh-peer-check: WARN — islanded run: {site} is judged against its last peer map, from {at}", file=sys.stderr)
            bad += judge(rows, peers, last_map_at=at)
            continue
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
        keep_map(repo, site, peers)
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
    ap.add_argument("--limit")
    ap.add_argument("--offline", action="store_true")
    a = ap.parse_args(argv)
    if a.sites:
        return sites_mode(a.inventory, a.repo, a.limit, a.offline or os.environ.get("GOAT_DEPLOY_OFFLINE") == "1")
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
