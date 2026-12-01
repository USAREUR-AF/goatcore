"""goat_known_hosts: the SSH options that check a goatnet machine's host key
against the goatnet's own known_hosts, as every play does (ops/ansible/ansible.cfg).

Each goatnet has one known_hosts, tracked in its overlay at
<overlay>/inventory/<goatnet>/known_hosts. GOAT_KNOWN_HOSTS names it by its
absolute path (the overlay's .envrc or wrapper exports it). A run refuses
(GB-457) when it is unset, relative, not a goatnet's known_hosts, or the file of
another goatnet than GOAT_GOATNET names, or when the run's goatnet is not
known (GOAT_GOATNET unset and none given). A lab of throwaway machines
(GOAT_LAB_SSH=1) may name any absolute file that is not a goatnet's own (a
goatnet's file is checked as on any run), or leave it unset and use
ops/ansible/inventory/known_hosts in this tree. ops/scripts/goatnet-known-hosts.py records keys in the file.

    goat_known_hosts.py check [--goatnet <name>]   prints the path, or the refusal (exit 1)
"""
import os
import re
import sys
from pathlib import Path

LAB_FILE = Path(__file__).resolve().parents[2] / "ansible" / "inventory" / "known_hosts"
SHAPE = re.compile(r"^/.*/inventory/([A-Za-z0-9][A-Za-z0-9_.-]*)/known_hosts$")


class Refused(SystemExit):
    """A refusal; uncaught, it ends the script with its message and exit 1."""
    def __init__(self, msg):
        super().__init__(msg)
        self.msg = msg

    def __str__(self):
        return self.msg


def check(value, goatnet=None, lab=False):
    """The goatnet's known_hosts for this run, or Refused naming what to supply."""
    if not value:
        if lab:
            return str(LAB_FILE)
        raise Refused("GB-457: GOAT_KNOWN_HOSTS is not set. Export the absolute path of this goatnet's "
                      "known_hosts, <overlay>/inventory/<goatnet>/known_hosts (the overlay's .envrc does this).")
    # The file as it resolves: a link to another goatnet's file is that file.
    # (Resolved whether or not the file is there yet: a link on the way to it counts.)
    if os.path.isabs(value):
        value = os.path.realpath(value)
    if lab and os.path.isabs(value) and not SHAPE.match(value):
        return value  # a lab's throwaway machines: any absolute file but a goatnet's
    if not os.path.isabs(value):
        raise Refused(f"GB-457: GOAT_KNOWN_HOSTS is {value!r}, a relative path. Export it as an absolute path, "
                      "<overlay>/inventory/<goatnet>/known_hosts.")
    if any(c.isspace() for c in value):
        raise Refused(f"GB-457: GOAT_KNOWN_HOSTS is {value!r}, which holds a space; name a path without one, "
                      "<overlay>/inventory/<goatnet>/known_hosts.")
    m = SHAPE.match(value)
    if not m:
        raise Refused(f"GB-457: GOAT_KNOWN_HOSTS is {value}, which is not a goatnet's known_hosts "
                      "(<overlay>/inventory/<goatnet>/known_hosts).")
    want = goatnet or os.environ.get("GOAT_GOATNET") or ""
    if not want:
        raise Refused(f"GB-457: this run's goatnet is not known, so GOAT_KNOWN_HOSTS ({value}) cannot be checked against it. "
                      "Name the goatnet: GOAT_GOATNET=<goatnet> (the overlay's .envrc does this; a goatbuilder verb sets it "
                      "from its environment).")
    if m.group(1) != want:
        raise Refused(f"GB-457: GOAT_KNOWN_HOSTS is goatnet {m.group(1)}'s known_hosts, and this run is for {want}. "
                      f"Export {want}'s: <overlay>/inventory/{want}/known_hosts.")
    return value


def path(goatnet=None):
    """The checked path from the environment; Refused when it may not be used."""
    return check(os.environ.get("GOAT_KNOWN_HOSTS", ""), goatnet, os.environ.get("GOAT_LAB_SSH") == "1")


def ssh_opts(goatnet=None):
    return ["-o", "StrictHostKeyChecking=yes", "-o", f"UserKnownHostsFile={path(goatnet)}", "-o", "GlobalKnownHostsFile=/dev/null",
            "-o", "KnownHostsCommand=none",
            "-o", "VerifyHostKeyDNS=no", "-o", "UpdateHostKeys=no"]


def ssh_opts_str(goatnet=None):
    import shlex
    return " ".join(shlex.quote(a) for a in ssh_opts(goatnet))


def main(argv):
    if not argv or argv[0] != "check":
        print(__doc__, file=sys.stderr)
        return 2
    goatnet = argv[argv.index("--goatnet") + 1] if "--goatnet" in argv[:-1] else None
    try:
        print(path(goatnet))
    except Refused as e:
        print(str(e), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
