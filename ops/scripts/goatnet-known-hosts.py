#!/usr/bin/env python3
"""goatnet-known-hosts.py: the SSH host keys of a goatnet's machines, in one
known_hosts file that every play checks against (ops/ansible/ansible.cfg).

  record <file> <name> [<name> ...]   read the machine's host public keys on stdin
                                       (one `<type> <base64> [comment]` per line)
                                       and record them under every name
  keys   <file> <name>                print the keys recorded under one name, one
                                       `<type> <base64>` per line (exit 1: none)
  forget <file> <name> [<name> ...]   remove every line that names one of them
  check  <file> <name> [<name> ...]   exit 0 when each name has a key recorded

record never replaces a key: a name that already holds a different key of the
same type, or any key while a key of another type is offered (a name that holds
any key is pinned), is refused (exit 3, GB-457), and nothing is written. A hashed entry
(`|1|...`) cannot be matched to a name, so a file holding one is refused for
record and forget alike. A machine rebuilt
on purpose is forgotten first (`forget`), by a person who knows why its key
changed. Hashed entries (`|1|...`) are kept as they are and never matched.

The file holds public keys only. It is written through a temporary file beside
it and renamed, mode 0644.

Exit: 0 done; 2 usage; 3 refused.
"""
import os
import sys
import tempfile

KEY_TYPES = ("ssh-ed25519", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384",
             "ecdsa-sha2-nistp521", "ssh-rsa")


def die(code, msg):
    print(f"goatnet-known-hosts: {msg}", file=sys.stderr)
    sys.exit(code)


def parse_keys(text):
    keys = {}
    for raw in text.splitlines():
        parts = raw.split()
        if len(parts) < 2 or parts[0] not in KEY_TYPES:
            continue
        keys[parts[0]] = parts[1]
    return keys


def read_lines(path):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read().splitlines()
    except FileNotFoundError:
        return []


def entry(line):
    """(names, type, key) of a plain known_hosts line, or None."""
    parts = line.split()
    if len(parts) < 3 or line.lstrip().startswith(("#", "|", "@")):
        return None
    return parts[0].split(","), parts[1], parts[2]


def write(path, lines):
    _write(path, lines)
    # The source-of-record check accepts the change as this run's own write
    # (ops/scripts/lib/standup_written.py), so the next play is not refused for it.
    tree = os.path.dirname(os.path.dirname(os.path.dirname(os.path.realpath(__file__))))
    if not os.path.realpath(path).startswith(tree + os.sep):
        return  # outside the tree the deploy runs from: not a file the check judges
    try:
        sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "lib"))
        import standup_written
        standup_written.record(tree, [path])
    except (ImportError, OSError):
        pass  # the record is an aid to a later check, never a reason to fail the write


def _write(path, lines):
    d = os.path.dirname(os.path.abspath(path))
    os.makedirs(d, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=d, prefix=".known-hosts-")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write("".join(ln + "\n" for ln in lines))
        os.chmod(tmp, 0o644)
        os.replace(tmp, path)
    except BaseException:
        if os.path.exists(tmp):
            os.unlink(tmp)
        raise


def valid_name(n):
    return n and all(c.isalnum() or c in ".-_:[]" for c in n)


def main(argv):
    if len(argv) < 3 or argv[0] not in ("record", "keys", "forget", "check") or (argv[0] == "keys" and len(argv) != 3):
        die(2, "usage: goatnet-known-hosts.py record|forget|check <file> <name> [<name> ...] | keys <file> <name>")
    verb, path, names = argv[0], argv[1], argv[2:]
    # Only a goatnet's own known_hosts is written (GB-457); a lab of throwaway
    # machines (GOAT_LAB_SSH=1) may name another file, but a goatnet's is checked.
    if verb not in ("check", "keys"):
        sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "lib"))
        import goat_known_hosts
        try:
            goat_known_hosts.check(path, lab=os.environ.get("GOAT_LAB_SSH") == "1")
        except goat_known_hosts.Refused as e:
            die(2, str(e).replace("GOAT_KNOWN_HOSTS is", "the file is", 1))
    bad = [n for n in names if not valid_name(n)]
    if bad:
        die(2, f"not a host name or address: {', '.join(bad)}")
    path = os.path.realpath(path)
    lines = read_lines(path)
    if verb != "check" and any(ln.lstrip().startswith("|") for ln in lines):
        die(3, f"GB-457: {path} holds a hashed entry, which cannot be matched to a name; remove it, then run again")
    if verb == "keys":
        found = sorted({(e[1], e[2]) for ln in lines if (e := entry(ln)) and names[0] in e[0]})
        for t, k in found:
            print(t, k)
        return 0 if found else 1
    if verb == "check":
        held = {n for ln in lines if (e := entry(ln)) for n in e[0]}
        missing = [n for n in names if n not in held]
        if missing:
            print(f"no host key recorded for {', '.join(missing)} in {path}")
            return 1
        return 0
    if verb == "forget":
        kept = [ln for ln in lines if not ((e := entry(ln)) and set(e[0]) & set(names))]
        if kept != lines:
            write(path, kept)
        print(f"forgot {len(lines) - len(kept)} line(s) for {', '.join(names)}")
        return 0
    keys = parse_keys(sys.stdin.read())
    if not keys:
        die(2, "no host public key on stdin")
    held = {}
    for ln in lines:
        e = entry(ln)
        if e:
            for n in e[0]:
                held.setdefault(n, {})[e[1]] = e[2]
    clash = [(n, t) for n in names for t, k in keys.items() if held.get(n, {}).get(t) not in (None, k)]
    clash += [(n, t) for n in names for t in keys if held.get(n) and t not in held[n]]
    if clash:
        what = ", ".join(f"{n} ({t})" for n, t in clash)
        named = sorted({n for n, _ in clash})
        die(3, f"GB-457: {what} already holds a different host key in {path}. The machine at that name is "
               f"not the one recorded. Nothing was recorded. If the machine was rebuilt on purpose, forget its "
               f"old keys first: goatnet-known-hosts.py forget {path} {' '.join(named)}")
    new = [f"{','.join(names)} {t} {k}" for t, k in sorted(keys.items())
           if any(held.get(n, {}).get(t) is None for n in names)]
    if new:
        write(path, lines + new)
    print(f"recorded {len(new)} key line(s) for {', '.join(names)}" if new else f"already recorded for {', '.join(names)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
