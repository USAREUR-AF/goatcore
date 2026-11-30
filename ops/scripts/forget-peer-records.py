#!/usr/bin/env python3
"""forget-peer-records.py: once a NetBird peer is deleted, remove what the
checkout recorded about it, so no record outlives the peer and points at an
address a later peer may be given.

  forget-peer-records.py --peer-id <id> [--ip <mesh address>] [--repo <dir>]

Removes, in the tree that holds the inventories:
  - each line of ops/ansible/inventory/mgmt-hosts-mesh.ini that names the peer
    (netbird_peer_id=<id>), or that points at its address when no id is on it;
  - every line of the goatnet's known_hosts (GOAT_KNOWN_HOSTS) that
    names the peer's mesh address (the line enrolment wrote); the machine's other
    addresses keep their keys.
Prints what it removed. Exit 0 done (nothing to remove is done); 2 usage.
"""
import argparse
import os
import re
import subprocess
import sys
from pathlib import Path


def drop_mesh_lines(text, peer_id, ip):
    kept, hosts, addrs = [], [], []
    for line in text.splitlines(keepends=True):
        s = line.strip()
        if s and not s.startswith(("#", ";", "[")):
            words = s.split()
            kv = dict(w.split("=", 1) for w in words[1:] if "=" in w)
            pid = kv.get("netbird_peer_id", "").strip("'\"")
            addr = kv.get("ansible_host", "").strip("'\"")
            if pid == peer_id or (not pid and ip and addr == ip):
                hosts.append(words[0])
                if addr:
                    addrs.append(addr)
                continue
        kept.append(line)
    return "".join(kept), hosts, addrs


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("--peer-id", required=True)
    ap.add_argument("--ip", default="")
    ap.add_argument("--repo", default=str(Path(__file__).resolve().parents[2]))
    a = ap.parse_args(argv)
    if not re.fullmatch(r"[A-Za-z0-9_-]+", a.peer_id) or (a.ip and not re.fullmatch(r"[0-9.]+", a.ip)):
        print("forget-peer-records: not a peer id or an address", file=sys.stderr)
        return 2
    repo = Path(a.repo)
    inv = repo / "ops/ansible/inventory/mgmt-hosts-mesh.ini"
    hosts, addrs = [], []
    if inv.is_file():
        text, hosts, addrs = drop_mesh_lines(inv.read_text(), a.peer_id, a.ip)
        if hosts:
            inv.write_text(text)
            # The source-of-record check accepts the edit as this run's own
            # (ops/scripts/lib/standup_written.py).
            try:
                sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
                import standup_written
                standup_written.record(repo, [inv])
            except (ImportError, OSError):
                pass  # the record is an aid to a later check, never a reason to fail
    for h in hosts:
        print(f"  removed {h} from {inv.relative_to(repo)}")
    # The address goes too, unless a line kept above still points at it: that
    # line is another peer's, and so are its keys.
    still = inv.is_file() and any(f"ansible_host={a.ip}" in ln.split() for ln in inv.read_text().splitlines()) if a.ip else True
    # Only the mesh address's keys go (the line mesh-enroll wrote, under the
    # address and the name): the machine's other addresses keep their pins.
    names = sorted({n for n in [None if still else a.ip, *addrs] if n})
    if names:
        sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
        import goat_known_hosts
        kh = goat_known_hosts.path()
        r = subprocess.run([sys.executable, str(Path(__file__).with_name("goatnet-known-hosts.py")), "forget", kh, *names],
                           capture_output=True, text=True)
        print(f"  {r.stdout.strip()} in {kh}" if r.returncode == 0 else f"  known_hosts: {r.stderr.strip()}")
    if not hosts:
        print(f"  no mesh inventory line names peer {a.peer_id}" + (f" or {a.ip}" if a.ip else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
