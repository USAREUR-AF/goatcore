#!/usr/bin/env python3
"""The five typed-confirmation variables are never committed.

The declarative cutover (docs/operations/object-store-migration.md) holds the
hard-to-undo acts of the MinIO to RustFS move behind a reviewed declaration
plus one typed `-e` on the command line, at run time, never committed:

  audit_subscriber_confirm_store_move                the handover
  audit_subscriber_return_accept_rustfs_only_events  the return's acceptance
                                                     of a named count
  minio_retire_ack_locked_data                       the retirement's
                                                     acknowledgement of
                                                     locked data
  rustfs_cutover_confirm_stop_first_writer           stage 5 of the play, the
                                                     point of no return
  rustfs_cutover_return_accept_rustfs_only_events    the play's return

Each takes the site id, so a command pasted between sites fails.

A role may declare one with an empty default, test it in a task condition, or
name it in a message. Docs may name it too. What none of them may do is
assign it a real value in a site's own settings: group_vars/**, host_vars/**,
or anything under an inventory/ directory. A committed value there would make
the acknowledgement automatic on every run instead of a deliberate act typed
once, on the host that is affected, at the moment it is needed.

Two checks:

  1. Every file under a group_vars, host_vars or inventory directory, whatever
     its extension (.yml, .yaml, .json, .ini, or none). A file that parses as
     a YAML or JSON mapping or list is walked as one. Any other file is read
     as an INI inventory (key=value, split on the first '='), and then
     scanned line by line for the name followed by ':' or '=' and a value. A
     .yml, .yaml or .json file that does not parse fails the check.
  2. Every role default (roles/<role>/defaults/**) that declares one of the
     five names declares it empty: a role default applies to every site.

Known limit: a playbook's own vars:, a vars_files entry outside these
directories, set_fact and include_role vars: are not scanned. A review of the
playbook is the check there; an extra variable on the command line is the
only intended way to give a value.

    python3 ops/ci/check-typed-confirmations.py              # the repository
    python3 ops/ci/check-typed-confirmations.py --root DIR   # another tree
"""

import argparse
import re
import shlex
import sys
from pathlib import Path

import yaml

REPO = Path(__file__).resolve().parents[2]

TARGET_NAMES = (
    "audit_subscriber_confirm_store_move",
    "audit_subscriber_return_accept_rustfs_only_events",
    "minio_retire_ack_locked_data",
    "rustfs_cutover_confirm_stop_first_writer",
    "rustfs_cutover_return_accept_rustfs_only_events",
)

STRICT_SUFFIXES = (".yml", ".yaml", ".json")
SCOPED_DIR_NAMES = ("group_vars", "host_vars", "inventory")

MESSAGE = (
    "is assigned a non-empty value here. The five typed confirmations ("
    + ", ".join(TARGET_NAMES)
    + ") are typed at run time with -e, one site at a time, and must never be committed."
)
DEFAULT_MESSAGE = (
    "has a non-empty role default. A role default applies to every site, so the "
    "typed confirmation would be given without anyone typing it. Declare it as \"\"."
)

# The name, then ':' or '=', then the rest of the line.
TOKEN = re.compile(r"(?<![A-Za-z0-9_])(" + "|".join(TARGET_NAMES) + r")\s*[:=]\s*(.*)$")
EMPTY_VALUES = ("", '""', "''", "~", "null", "Null", "NULL")


def in_scope(rel_parts):
    """True when any ancestor directory of this file is group_vars, host_vars
    or inventory. The file itself (the last part) is not a directory."""
    return any(part in SCOPED_DIR_NAMES for part in rel_parts[:-1])


def is_role_default(rel_parts):
    """True for roles/<role>/defaults/<anything>.yml or .yaml."""
    if Path(rel_parts[-1]).suffix.lower() not in (".yml", ".yaml"):
        return False
    # roles, <role>, defaults, then at least the file itself.
    for i in range(len(rel_parts) - 3):
        if rel_parts[i] == "roles" and rel_parts[i + 2] == "defaults":
            return True
    return False


def is_nonempty(value_node):
    """A YAML null, an empty string or a blank string is allowed (the typed
    name declared with nothing in it). Anything else, including a Jinja
    expression, a number or a nested structure, is an assignment."""
    if isinstance(value_node, yaml.ScalarNode):
        if value_node.tag == "tag:yaml.org,2002:null":
            return False
        return value_node.value.strip() != ""
    return True


def walk_node(node):
    """(line, name) pairs for every non-empty assignment of a target name,
    anywhere in the document, found by walking the composed node tree (which
    keeps line marks; the constructed Python objects do not)."""
    found = []
    if isinstance(node, yaml.MappingNode):
        for key_node, value_node in node.value:
            if (isinstance(key_node, yaml.ScalarNode)
                    and key_node.value in TARGET_NAMES
                    and is_nonempty(value_node)):
                found.append((key_node.start_mark.line + 1, key_node.value))
            found += walk_node(key_node)
            found += walk_node(value_node)
    elif isinstance(node, yaml.SequenceNode):
        for child in node.value:
            found += walk_node(child)
    return found


def compose(text):
    """(docs, error): the composed YAML documents, or the parse error."""
    try:
        return list(yaml.compose_all(text, Loader=yaml.SafeLoader)), None
    except yaml.YAMLError as e:
        return None, e


def structured(docs):
    """True when a document is a mapping or a list. An INI file can parse as
    one plain YAML scalar; that is not a structure to walk."""
    return any(isinstance(d, (yaml.MappingNode, yaml.SequenceNode)) for d in docs or [])


def strip_comment(raw):
    return raw.split("#", 1)[0].split(";", 1)[0].strip()


def ini_findings(text):
    """(line, name) for key=value assignments, as Ansible's INI inventory reads
    them: a [group:vars] line is split on its first '=', and a host line is a
    host name followed by key=value tokens."""
    found = []
    for lineno, raw in enumerate(text.splitlines(), start=1):
        line = strip_comment(raw)
        if not line or line.startswith("["):
            continue
        if "=" in line:
            key, _, value = line.partition("=")
            if key.strip() in TARGET_NAMES and value.strip() not in EMPTY_VALUES:
                found.append((lineno, key.strip()))
        try:
            tokens = shlex.split(line)
        except ValueError:
            tokens = line.split()
        for tok in tokens:
            if "=" not in tok:
                continue
            key, _, value = tok.partition("=")
            if key in TARGET_NAMES and value.strip() not in EMPTY_VALUES:
                found.append((lineno, key))
    return found


def token_findings(text):
    """(line, name) for any line that names a target followed by ':' or '='
    and a value, in a file that is neither structured YAML nor plain INI."""
    found = []
    for lineno, raw in enumerate(text.splitlines(), start=1):
        for match in TOKEN.finditer(strip_comment(raw)):
            if match.group(2).strip() not in EMPTY_VALUES:
                found.append((lineno, match.group(1)))
    return found


def scan_scoped_file(path, rel):
    text = path.read_text(encoding="utf-8", errors="replace")
    docs, error = compose(text)
    if docs is not None and structured(docs):
        found = [pair for doc in docs if doc is not None for pair in walk_node(doc)]
    elif error is not None and path.suffix.lower() in STRICT_SUFFIXES:
        return [f"{rel}: (the file does not parse: {str(error).splitlines()[0]})"]
    else:
        found = ini_findings(text) + token_findings(text)
    return [f"{rel}:{line}: {name!r} {MESSAGE}" for line, name in sorted(set(found))]


def scan_role_default(path, rel):
    docs, error = compose(path.read_text(encoding="utf-8", errors="replace"))
    if error is not None:
        return [f"{rel}: (the file does not parse: {str(error).splitlines()[0]})"]
    found = [pair for doc in docs if doc is not None for pair in walk_node(doc)]
    return [f"{rel}:{line}: {name!r} {DEFAULT_MESSAGE}" for line, name in sorted(set(found))]


def scan(root):
    bad = []
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        rel = path.relative_to(root)
        if in_scope(rel.parts):
            bad += scan_scoped_file(path, rel)
        elif is_role_default(rel.parts):
            bad += scan_role_default(path, rel)
    return bad


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", type=Path, default=REPO)
    args = ap.parse_args(argv)
    bad = scan(args.root)
    for line in bad:
        print(line, file=sys.stderr)
    if bad:
        print(f"check-typed-confirmations: {len(bad)} committed value(s) of a typed confirmation", file=sys.stderr)
        return 1
    print("check-typed-confirmations: no group_vars, host_vars, inventory file or role default gives a typed "
          "confirmation a value")
    return 0


if __name__ == "__main__":
    sys.exit(main())
