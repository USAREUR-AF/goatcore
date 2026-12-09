#!/usr/bin/env python3
"""Every Hydra OAuth2 client write in ops/ansible runs only at the hub, and
only after its client id is refused when shaped like a UUID.

An OAuth2 client is a class 5 write (island-mode-write-inventory.md K15): one
site writes it and it replicates. Each task that writes one (an
ansible.builtin.uri call to Hydra's /admin/clients with a method other than
GET) must come after two tasks, in the order the tasks run: in the same task
file, or, in a play, in its pre_tasks or earlier in the same task list.

- An include of roles/ory/tasks/hub-only.yml. It refuses away from the hub, as
  the site's own record says, before the write (GB-562, GB-563, GB-564).
- An assert whose `that` uses the hydra_client_id_uuid_shaped filter
  (ops/ansible/filter_plugins/hydra_client_id.py). NetBird keys a user row by
  the token's subject, and a client's own token carries its client id, so a
  client id equal to a person's Kratos identity id stands in for that person.

A role whose client write is reached only through a play is still checked in
its own task file: the role is the writer.

ID_EXEMPT names the one writer that needs no id assert, with the reason: its
client id is not configuration but the id Hydra generated, read back from
Hydra, and it changes one field of a client it did not create.

    python3 ops/ci/check-hydra-client-writers.py              # the repository
    python3 ops/ci/check-hydra-client-writers.py --root DIR   # another tree
"""

import argparse
import sys
from pathlib import Path

import yaml

REPO = Path(__file__).resolve().parents[2]
SKIP_DIRS = {"tests", "test", "group_vars", "host_vars", "inventory", "files", "templates", "defaults", "vars", "meta"}
URI = ("uri", "ansible.builtin.uri")
INCLUDES = ("include_tasks", "ansible.builtin.include_tasks", "import_tasks", "ansible.builtin.import_tasks")
ASSERTS = ("assert", "ansible.builtin.assert", "ansible.legacy.assert")
ID_FILTER = "hydra_client_id_uuid_shaped"
PLAY_LISTS = ("pre_tasks", "tasks", "post_tasks", "handlers")
NESTED = ("block", "rescue", "always")
REQUIRED = frozenset({"gate", "id"})


class Loader(yaml.SafeLoader):
    """Safe YAML that reads Ansible's own tags (!unsafe, !vault) as plain values."""


Loader.add_multi_constructor("!", lambda loader, suffix, node: (
    loader.construct_scalar(node) if isinstance(node, yaml.ScalarNode) else None))


def is_gate(task):
    for key in INCLUDES:
        target = task.get(key)
        if isinstance(target, dict):
            target = target.get("file")
        if isinstance(target, str) and target.rstrip('"').endswith("ory/tasks/hub-only.yml"):
            return True
        if isinstance(target, str) and target == "hub-only.yml":
            return True
    return False


def is_id_check(task):
    """An assert whose `that` applies the hydra_client_id_uuid_shaped filter."""
    for key in ASSERTS:
        args = task.get(key)
        if isinstance(args, dict):
            that = args.get("that")
            items = that if isinstance(that, list) else [that]
            if any(isinstance(t, str) and ID_FILTER in t for t in items):
                return True
    return False


def client_write(task):
    for key in URI:
        args = task.get(key)
        if not isinstance(args, dict):
            continue
        url = str(args.get("url", ""))
        method = str(args.get("method", "GET")).strip().upper()
        if "/admin/clients" in url and method != "GET":
            return task.get("name") or url
    return None


def walk(tasks, done, found):
    """Tasks in the order they run. `done` is the set of required tasks ("gate",
    "id") that have run; returns that set as it stands at the end. Each write
    run before both is added to `found` as (name, missing)."""
    for task in tasks or []:
        if not isinstance(task, dict):
            continue
        if is_gate(task):
            done = done | {"gate"}
            continue
        if is_id_check(task):
            done = done | {"id"}
        before = done
        for key in NESTED:
            if isinstance(task.get(key), list):
                after = walk(task[key], before, found)
                if key == "block":
                    done = after
        name = client_write(task)
        missing = REQUIRED - done
        if name and missing:
            found.append((name, missing))
    return done


def is_play(item):
    """A play, or a playbook import in any spelling (import_playbook,
    ansible.builtin.import_playbook, ansible.legacy.import_playbook)."""
    return isinstance(item, dict) and (
        "hosts" in item or any(k == "import_playbook" or k.endswith(".import_playbook") for k in item))


def check_file(path):
    """(name, missing) for each Hydra client write in this file that a required
    task does not precede. A file that does not parse is reported with name
    None: it cannot be shown to be gated."""
    try:
        doc = yaml.load(path.read_text(), Loader=Loader)  # noqa: S506 (a SafeLoader)
    except yaml.YAMLError as e:
        return [(None, f"the file does not parse: {str(e).splitlines()[0]}")]
    if not isinstance(doc, list):
        return []
    found = []
    if any(is_play(x) for x in doc):
        for play in doc:
            done = frozenset()
            for key in PLAY_LISTS:
                done = walk(play.get(key), done, found)
    else:
        walk(doc, frozenset(), found)
    return found


ID_EXEMPT = {
    "ops/ansible/trust-sandbox-oidc-client.yml":
        "patches skip_consent on the sandbox's gate client, found by redirect URI; its id is the one Hydra "
        "generated when a person created the client on the sandbox VM, not configuration",
}

MESSAGES = {
    "gate": "include of roles/ory/tasks/hub-only.yml",
    "id": f"assert using the {ID_FILTER} filter on its client id",
}


def scan(root):
    base = root / "ops" / "ansible"
    bad = []
    for path in sorted(base.rglob("*.yml")):
        rel = path.relative_to(base)
        if any(part in SKIP_DIRS for part in rel.parts[:-1]):
            continue
        exempt = {"id"} if path.relative_to(root).as_posix() in ID_EXEMPT else set()
        for name, missing in check_file(path):
            if name is None:
                bad.append(f"{path.relative_to(root)}: {missing}")
                continue
            for need in sorted(missing - exempt):
                bad.append(f"{path.relative_to(root)}: {name!r} writes a Hydra OAuth2 client with no {MESSAGES[need]} before it")
    return bad


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", type=Path, default=REPO)
    args = ap.parse_args(argv)
    bad = scan(args.root)
    for line in bad:
        print(line, file=sys.stderr)
    if bad:
        print(f"check-hydra-client-writers: {len(bad)} required task(s) missing before a Hydra client write",
              file=sys.stderr)
        return 1
    print("check-hydra-client-writers: every Hydra client write in ops/ansible runs after the hub-only gate "
          f"and, outside ID_EXEMPT, an assert using {ID_FILTER}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
