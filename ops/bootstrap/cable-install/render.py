#!/usr/bin/env python3
"""render.py <template> — fill a cable-install template from the environment, to stdout.

HOST, USER_NAME and HASH are required; LUKS is required only by templates that name it.
The SSH keys come from ./authorized_keys (one public key per line, # comments allowed).

Every value is written so the rendered file parses whatever the value holds, or refused
before anything is written: a rendered seed or late.sh that does not parse fails only
after the installer has erased the disk.
  HOST, USER_NAME, HASH  refused unless they are a host name, a user name and a crypt(3)
                         hash: they also appear inside other strings in the templates.
  keys                   each written as a JSON string, a valid YAML double-quoted scalar.
  LUKS                   "__LUKS__" (YAML) becomes a JSON string, '__LUKS__' (shell) is
                         shell-quoted; a template naming __LUKS__ any other way is refused,
                         as is an empty passphrase or one with a newline.
"""
import json
import os
import re
import shlex
import sys

PATTERNS = {
    "HOST": re.compile(r"[A-Za-z0-9][A-Za-z0-9-]{0,62}"),
    "USER_NAME": re.compile(r"[a-z_][a-z0-9_-]{0,31}"),
    "HASH": re.compile(r"\$[0-9a-z]+\$[./A-Za-z0-9$=,]+"),
}


def refuse(msg: str) -> int:
    print(f"render.py: {msg}; nothing was written", file=sys.stderr)
    return 1


def render(template: str, env: dict, keys: list) -> str:
    """The filled template. Raises ValueError naming the value it refuses."""
    for name, pat in PATTERNS.items():
        if not pat.fullmatch(env[name]):
            raise ValueError(f"{name} is not a {name.lower().replace('_', ' ')} this seed can carry")
    out = template
    for name, value in (("__HOST__", env["HOST"]), ("__USER__", env["USER_NAME"]), ("__HASH__", env["HASH"])):
        out = out.replace(name, value)
    out = out.replace("__KEYS_YAML__", "\n".join(f"      - {json.dumps(k)}" for k in keys))
    if "__LUKS__" in out:
        luks = env["LUKS"]
        if not luks or "\n" in luks or "\0" in luks:
            raise ValueError("LUKS is empty or holds a newline")
        out = out.replace('"__LUKS__"', json.dumps(luks)).replace("'__LUKS__'", shlex.quote(luks))
        if "__LUKS__" in out:
            raise ValueError("the template names __LUKS__ outside \"...\" or '...'")
    return out


def main() -> int:
    template = open(sys.argv[1]).read()
    keys = [k.strip() for k in open("authorized_keys") if k.strip() and not k.startswith("#")]
    if not keys:
        return refuse("authorized_keys holds no key")
    try:
        sys.stdout.write(render(template, os.environ, keys))
    except (KeyError, ValueError) as e:
        return refuse(str(e))
    return 0


if __name__ == "__main__":
    sys.exit(main())
