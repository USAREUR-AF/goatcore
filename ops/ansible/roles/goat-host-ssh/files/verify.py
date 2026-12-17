#!/usr/bin/env python3
"""Check what the installed OpenSSH server reads. Keep its full trace private."""

import hashlib
import ipaddress
import os
import stat
import subprocess
import sys
from pathlib import Path

DROP_IN = "/etc/ssh/sshd_config.d/00-goat-host.conf"
RECEIPT = Path("/run/goat-host-ssh.reloaded")
SETTINGS = ("x11forwarding", "permitemptypasswords", "permituserenvironment")


def preflight():
    """Only take over a root-owned fragment dedicated to these settings."""
    path = Path(DROP_IN)
    for parent in (path.parent.parent, path.parent):
        info = parent.lstat()
        if not stat.S_ISDIR(info.st_mode) or info.st_uid or info.st_mode & 0o022:
            sys.exit(f"Unsafe SSH directory: {parent}")
    try:
        info = path.lstat()
    except FileNotFoundError:
        return "absent"
    mode = stat.S_IMODE(info.st_mode)
    if (
        not stat.S_ISREG(info.st_mode)
        or info.st_nlink != 1
        or info.st_uid
        or info.st_gid
        or mode not in (0o600, 0o644)
    ):
        sys.exit(f"Unsafe SSH drop-in: {path}")
    for line in path.read_text().splitlines():
        words = line.partition("#")[0].split()
        if words and words[0].lower() not in SETTINGS:
            sys.exit(f"Unrelated SSH setting in {path}")
    return f"{mode:04o}"


def check(label, *args):
    result = subprocess.run(
        ["/usr/sbin/sshd", "-T", "-ddd", *args],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode:
        sys.exit(f"sshd rejected the {label} configuration")
    if f"including {DROP_IN}\n" not in result.stderr:
        sys.exit(f"sshd did not include {DROP_IN} for {label}")
    lines = result.stdout.splitlines()
    for key in SETTINGS:
        if f"{key} no" not in lines:
            sys.exit(
                f"Expected {key} no for {label}. Check Include order and Match rules."
            )


def operator_context():
    user = os.environ["GOAT_SSH_OPERATOR"]
    if not user or "," in user:
        sys.exit("Invalid operator name for sshd -C")
    context = f"user={user}"
    # Other transports supply the operator name only.
    connection = os.environ["GOAT_SSH_CONNECTION"]
    if connection:
        peer, _, local, port = connection.split()
        peer = ipaddress.ip_address(peer)
        local = ipaddress.ip_address(local)
        context += f",host={peer},addr={peer},laddr={local},lport={int(port)}"
    return context


def config_version():
    """Include the directory so even a temporary override leaves a trace."""
    directory = Path(DROP_IN).parent
    inputs = [
        Path("/etc/ssh/sshd_config"),
        directory,
        *sorted(directory.glob("*.conf")),
    ]
    digest = hashlib.sha256()
    for path in inputs:
        info = path.stat()
        digest.update(f"{info.st_dev}:{info.st_ino}:{info.st_ctime_ns}\n".encode())
    return digest.hexdigest()


def pending_reload():
    """A previous run may have stopped between replacing the file and reloading."""
    version = config_version()
    try:
        receipt = RECEIPT.lstat()
    except FileNotFoundError:
        return True
    if not stat.S_ISREG(receipt.st_mode) or receipt.st_uid or receipt.st_mode & 0o022:
        sys.exit(f"Unsafe SSH reload receipt: {RECEIPT}")
    return RECEIPT.read_text() != version


if __name__ == "__main__":
    if sys.argv[1:] == ["preflight"]:
        prior = preflight()
        subprocess.run(["/usr/sbin/sshd", "-t"], check=True)
        print(prior)
    elif sys.argv[1:] == ["effective"]:
        check("global")
        check("operator", "-C", operator_context())
        print("reload" if pending_reload() else "current")
    elif sys.argv[1:] == ["version"]:
        print(config_version())
    else:
        sys.exit("Expected preflight, effective or version")
