#!/usr/bin/env python3
"""Print the hosts of the given inventory groups that the observability role runs on.

site-bootstrap.yml applies roles/observability (postgres-exporter and the rest of
the on-host monitoring stack, ops/compose/mgmt-host/docker-compose.obs.yml) where
`has_mgmt_api | default(false) | bool` and not `has_obs_host | default(false) | bool`.
This prints the hosts of the groups that meet that condition, colon-joined, for an
ansible host pattern; nothing when none does. A `!<group>` entry leaves that
group's hosts out wherever it stands in the list, as an ansible pattern does. A group
the inventory lacks is skipped with a warning, as `ansible -l` skips it. tests/test_spock_public_execute.py
keeps the condition here equal to site-bootstrap.yml's.

usage (from ops/ansible): observability-role-hosts.py -i <inventory> [-i ...] <group>[:<group>|:!<group>...]
"""
import argparse
import json
import subprocess
import sys

TRUE = {"1", "true", "yes", "on", "y", "t"}


def as_bool(v):
    # Ansible's `bool` filter: a true boolean, a non-zero number, or one of TRUE as a string.
    if isinstance(v, bool):
        return v
    if isinstance(v, (int, float)):
        return v != 0
    return str(v).strip().lower() in TRUE


def runs_observability(hostvars):
    return as_bool(hostvars.get("has_mgmt_api", False)) and not as_bool(hostvars.get("has_obs_host", False))


def hosts_of(inv, group, seen=None):
    seen = set() if seen is None else seen
    if group in seen:
        return []
    seen.add(group)
    if group not in inv:
        # As ansible's -l does with a pattern that matches nothing: say so and go on.
        # spock-mesh-wire.yml, run with the same inventories and groups, skips it too.
        print(f"observability-role-hosts: warning: group {group} is not in the inventory", file=sys.stderr)
        return []
    out = list(inv[group].get("hosts", []))
    for child in inv[group].get("children", []):
        out += hosts_of(inv, child, seen)
    return out


def select(inv, groups):
    hostvars = inv.get("_meta", {}).get("hostvars", {})
    excluded = set()
    for g in groups:
        if g.startswith("!"):
            excluded.update(hosts_of(inv, g[1:]))
    picked = []
    for g in groups:
        if g.startswith("!"):
            continue
        for h in hosts_of(inv, g):
            if h not in picked and h not in excluded and runs_observability(hostvars.get(h, {})):
                picked.append(h)
    return picked


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("-i", dest="inventory", action="append", required=True)
    ap.add_argument("groups")
    a = ap.parse_args(argv)
    cmd = ["ansible-inventory", "--list"]
    for i in a.inventory:
        cmd += ["-i", i]
    inv = json.loads(subprocess.run(cmd, capture_output=True, text=True, check=True).stdout)
    print(":".join(select(inv, [g for g in a.groups.split(":") if g])))
    return 0


if __name__ == "__main__":
    sys.exit(main())
