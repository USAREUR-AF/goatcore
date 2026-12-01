#!/usr/bin/env python3
"""forget-peer-records.py: once a NetBird peer is deleted, remove what the
checkout recorded about it, so no record outlives the peer and points at an
address a later peer may be given.

  forget-peer-records.py --peer-id <id> [--ip <mesh address>] [--repo <dir>]
  forget-peer-records.py --check [--repo <dir>]     the checks alone, before a peer is deleted

Removes, in the tree that holds the inventories:
  - each line of ops/ansible/inventory/mgmt-hosts-mesh.ini that names the peer
    (netbird_peer_id=<id>), or that points at its address when no id is on it;
  - every line of the goatnet's known_hosts (GOAT_KNOWN_HOSTS) that
    names the peer's mesh address (the line enrolment wrote); the machine's other
    addresses keep their keys;
  - the top-level mesh_ip_a / mesh_ip_b (and core_mesh_ip_a / core_mesh_ip_b in
    the site's obs group) of the removed line's own site group, when it is the
    address: standup-mesh-record.py's records. Each becomes TBD_<NAME>, which the
    stand-up's config preflight refuses until the machine that replaces it records
    its own.
The certificate manifests and the mesh DNS zone that still name the address are
listed, not edited: a person reissues and regenerates them.
Unless another live line of the mesh inventory still points at the address
(another peer's), in which case nothing keyed by the address is touched.

Every check comes before any write: the tree's mesh inventory and the goatnet's
known_hosts (GOAT_KNOWN_HOSTS, for GOAT_GOATNET) must be usable, or nothing is
changed. The addresses being forgotten are kept in the operator's state directory
until every record of them is gone, so a run that stopped part way is finished by
running it again with the same --peer-id.

Prints what it removed. Exit 0 done (nothing to remove is done); 1 a record could
not be removed (the known_hosts forget failed); 2 usage, or the known_hosts may not
be used; 3 the tree holds no mesh inventory, or a certificate manifest or the mesh
DNS zone still names the address.
"""
import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

LIB = Path(__file__).resolve().parent / "lib"
# standup-mesh-record.py's records of a site's mesh addresses, at the top level only.
MESH_VAR = re.compile(r"^(?P<key>mesh_ip_a|mesh_ip_b|core_mesh_ip_a|core_mesh_ip_b)(?P<sep>:[ \t]*)(?P<q>[\"']?)(?P<ip>[0-9.]+)(?P=q)(?P<rest>[ \t]*(#.*)?)$")


def live_lines(text):
    """(line, group, host, {key: value}) for each host line of an INI inventory."""
    group = ""
    for line in text.splitlines(keepends=True):
        s = line.strip()
        if s.startswith("[") and s.endswith("]"):
            group = s[1:-1].split(":")[0]
            yield line, None, None, None
            continue
        if not s or s.startswith(("#", ";")):
            yield line, None, None, None
            continue
        words = s.split()
        kv = {k: v.strip("'\"") for k, v in (w.split("=", 1) for w in words[1:] if "=" in w)}
        yield line, group, words[0], kv


def drop_mesh_lines(text, peer_id, ip):
    """The inventory without the peer's lines, and the removed lines' hosts, addresses and groups."""
    kept, hosts, addrs, groups = [], [], [], []
    for line, group, host, kv in live_lines(text):
        if host is not None:
            pid, addr = kv.get("netbird_peer_id", ""), kv.get("ansible_host", "")
            if pid == peer_id or (not pid and ip and addr == ip):
                hosts.append(host)
                groups.append(group)
                if addr:
                    addrs.append(addr)
                continue
        kept.append(line)
    return "".join(kept), hosts, addrs, groups


def points_at(text, ip):
    """Whether a live line of the mesh inventory gives a host this address."""
    return any(host is not None and ip in (kv.get("ansible_host"), kv.get("ansible_ssh_host")) for _, _, host, kv in live_lines(text))


def pending_file(repo):
    sys.path.insert(0, str(LIB))
    import standup_written
    return Path(standup_written.state_dir(repo)) / "forget-peer-records-pending.json"


def read_pending(f):
    """The addresses earlier runs are still forgetting, by peer id. A file that
    is there and unreadable, or not that shape, is refused: read as empty, a
    retry would finish with an old address's records still in place."""
    if not f.exists():
        return {}
    try:
        doc = json.loads(f.read_text())
    except (OSError, ValueError) as e:
        raise SystemExit(f"forget-peer-records: {f} cannot be read ({e}); it holds the addresses earlier runs "
                         "are still forgetting. Repair or remove it by hand. Nothing was changed.")
    ok = isinstance(doc, dict) and all(isinstance(v, dict) and all(isinstance(x, str) for k in ("ips", "groups") for x in v.get(k, []))
                                       for v in doc.values())
    if not ok:
        raise SystemExit(f"forget-peer-records: {f} is not a pending-forget record. Repair or remove it by hand. Nothing was changed.")
    return doc


def write_pending(f, doc):
    f.parent.mkdir(parents=True, exist_ok=True)
    tmp = f.with_suffix(".tmp")
    tmp.write_text(json.dumps(doc, indent=1, sort_keys=True))
    os.replace(tmp, f)


def mesh_var_edits(repo, groups, ips):
    """{file: new text} for the address records of the removed lines' own site groups."""
    gv = repo / "ops/ansible/group_vars"
    dirs = set()
    for g in groups:
        if not g:
            continue
        dirs.add(gv / g)
        if g.endswith("_hosts") and not g.endswith("_obs_hosts"):
            dirs.add(gv / (g[: -len("_hosts")] + "_obs_hosts"))
    out = {}
    for d in sorted(dirs):
        files = sorted(d.glob("*.yml")) + sorted(d.glob("*.yaml")) if d.is_dir() else []
        for f in files:
            lines = f.read_text().splitlines(keepends=True)
            new = []
            for ln in lines:
                m = MESH_VAR.match(ln.rstrip("\n"))
                if m and m.group("ip") in ips:
                    ln = f"{m.group('key')}{m.group('sep')}TBD_{m.group('key').upper()}{m.group('rest')}\n"
                    print(f"  {f.relative_to(repo)}: {m.group('key')} was {m.group('ip')}, now TBD_{m.group('key').upper()}")
                new.append(ln)
            if new != lines:
                out[f] = "".join(new)
    return out


def still_named(repo, ips):
    """Certificate manifests and mesh DNS files that still name an address, as path:line."""
    if not ips:
        return []
    word = re.compile(r"(?<![0-9.])(" + "|".join(re.escape(i) for i in ips) + r")(?![0-9])")
    left = []
    for d in ("ops/enrollment/manifests", "ops/dns"):
        base = repo / d
        for f in sorted(p for p in base.rglob("*") if p.is_file()) if base.is_dir() else []:
            try:
                text = f.read_text()
            except (OSError, UnicodeDecodeError):
                continue
            left += [f"{f.relative_to(repo)}:{n}" for n, ln in enumerate(text.splitlines(), 1) if word.search(ln)]
    return left


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("--peer-id", default="")
    ap.add_argument("--check", action="store_true", help="the checks only: exit 0 when a forget could be made here")
    ap.add_argument("--ip", default="")
    ap.add_argument("--repo", default=str(Path(__file__).resolve().parents[2]))
    a = ap.parse_args(argv)
    if (not a.check and not re.fullmatch(r"[A-Za-z0-9_-]+", a.peer_id)) or (a.ip and not re.fullmatch(r"[0-9.]+", a.ip)):
        print("forget-peer-records: not a peer id or an address", file=sys.stderr)
        return 2
    repo = Path(a.repo)
    inv = repo / "ops/ansible/inventory/mgmt-hosts-mesh.ini"
    # Every check first: nothing is written unless every write can be made.
    if not inv.is_file():
        print(f"forget-peer-records: {inv} does not exist: run this in the goatnet's tree, the one its plays run from. Nothing was changed.", file=sys.stderr)
        return 3
    sys.path.insert(0, str(LIB))
    import goat_known_hosts
    try:
        kh = goat_known_hosts.path()
    except goat_known_hosts.Refused as e:
        print(f"forget-peer-records: {e} Nothing was changed.", file=sys.stderr)
        return 2
    if a.check:
        print(f"forget-peer-records: the records of a deleted peer can be removed here ({inv.relative_to(repo)}, {kh})")
        return 0
    pend_f = pending_file(repo)
    pending = read_pending(pend_f)
    mine = pending.get(a.peer_id, {})

    text, hosts, addrs, groups = drop_mesh_lines(inv.read_text(), a.peer_id, a.ip)
    groups = sorted({*groups, *mine.get("groups", [])})
    # An address an earlier run left pending that a live line holds again was
    # recorded since, for the peer that has it now: it is no longer this peer's,
    # and its records are left alone.
    for ip in mine.get("ips", []):
        if points_at(text, ip):
            print(f"  {ip}: recorded again since for the peer that holds it now; left alone and no longer pending")
    # The addresses this peer held, unless a line kept still points at one: that
    # line is another peer's, and so are its records.
    ips = sorted({x for x in [a.ip, *addrs, *mine.get("ips", [])] if x and not points_at(text, x)})
    edits = mesh_var_edits(repo, groups, ips)
    if ips or hosts:
        pending[a.peer_id] = {"ips": ips, "groups": groups}
        write_pending(pend_f, pending)
    elif a.peer_id in pending:
        del pending[a.peer_id]
        write_pending(pend_f, pending)

    # Then the writes, the mesh inventory first.
    written = []
    if hosts:
        inv.write_text(text)
        written.append(inv)
    for f, t in edits.items():
        f.write_text(t)
        written.append(f)
    if written:
        # The source-of-record check accepts each edit as this run's own
        # (ops/scripts/lib/standup_written.py).
        try:
            import standup_written
            standup_written.record(repo, written)
        except (ImportError, OSError):
            pass  # the record is an aid to a later check, never a reason to fail
    for h in hosts:
        print(f"  removed {h} from {inv.relative_to(repo)}")
    if not hosts:
        print(f"  no mesh inventory line names peer {a.peer_id}" + (f" or {a.ip}" if a.ip else ""))
    rc = 0
    if ips:
        # Only the mesh address's keys go (the line mesh-enroll wrote): the
        # machine's other addresses keep their pins.
        r = subprocess.run([sys.executable, str(Path(__file__).with_name("goatnet-known-hosts.py")), "forget", kh, *ips],
                           capture_output=True, text=True)
        if r.returncode == 0:
            print(f"  {r.stdout.strip()} in {kh}")
        else:
            print(f"forget-peer-records: the host keys under {', '.join(ips)} were not removed from {kh}: {r.stderr.strip()}", file=sys.stderr)
            rc = 1
    left = still_named(repo, ips)
    for where in left:
        print(f"  still names the freed address: {where} (reissue or regenerate it)")
    if left:
        print("forget-peer-records: a certificate manifest or the mesh DNS zone still names the freed address; "
              "a run that reads it reaches whichever peer holds that address now", file=sys.stderr)
        rc = rc or 3
    if rc == 0 and a.peer_id in pending:
        del pending[a.peer_id]
        write_pending(pend_f, pending)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
