"""goat_known_hosts: the SSH options that check a goatnet machine's host key
against the goatnet's own known_hosts, as every play does (ops/ansible/ansible.cfg).
GOAT_KNOWN_HOSTS names the file (default ops/ansible/inventory/known_hosts in
this tree); ops/scripts/goatnet-known-hosts.py records keys in it."""
import os
from pathlib import Path


def path():
    return os.environ.get("GOAT_KNOWN_HOSTS") or str(Path(__file__).resolve().parents[2] / "ansible" / "inventory" / "known_hosts")


def ssh_opts():
    return ["-o", "StrictHostKeyChecking=yes", "-o", f"UserKnownHostsFile={path()}", "-o", "GlobalKnownHostsFile=/dev/null"]


def ssh_opts_str():
    import shlex
    return " ".join(shlex.quote(a) for a in ssh_opts())
