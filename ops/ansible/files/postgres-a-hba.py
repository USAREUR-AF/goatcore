#!/usr/bin/env python3
"""Keep goat's own lines in postgres-a's pg_hba.conf and pg_ident.conf.

usage: postgres-a-hba.py CONTAINER SPEC

SPEC is base64 of JSON:
  {"hba_blocks": [{"name": NAME, "anchor": REGEX, "types": [TYPE, ...],
                   "lines": [LINE, ...]}, ...],
   "ident_lines": [LINE, ...]}

pg_hba.conf is the server's hba_file (SHOW hba_file), edited in place. Each
hba block is kept between two marker
lines, `# --- BEGIN goat <NAME> ---` and `# --- END goat <NAME> ---`, directly
above the first line that matches its anchor, so its rules match before that
line's. Each run takes out every block it finds and writes the blocks again
from SPEC, so a rerun does not add a second copy, and every line outside the
blocks, lines other tasks add included, stays as it is. A block with no
lines is taken out.

pg_ident.conf is the server's ident_file (SHOW ident_file). The ident lines
are one block, `ident`, at the end of the file.

Each line is refused, before anything is written, when it is not one of the
block's types, names `trust`, or is a `local` line for database `all` and user
`all` (that would take over the socket connections the roles make with
docker exec psql).
An ident line is MAP SYSTEM-USER PG-USER.

A file is written only when its content changes, in place, so its owner and
mode stay, and Postgres then reloads. When there is something to keep or
take out, the checks follow: no row of pg_hba_file_rules or
pg_ident_file_mappings has an error, and each line of each hba block is a
rule, before the rule its block's anchor matches. With no lines and no block
in either file, nothing is written and nothing is checked.

Prints {"hba_changed": BOOL, "ident_changed": BOOL} as one JSON line. Exits 1
with a message when a line is refused, an anchor is not found or a check
fails; 2 on a usage error.
"""
import base64
import json
import re
import subprocess
import sys

IDENT_BLOCK = "ident"


class Refused(Exception):
    pass


def begin(name):
    return f"# --- BEGIN goat {name} ---"


def end(name):
    return f"# --- END goat {name} ---"


def is_rule(line):
    s = line.strip()
    return bool(s) and not s.startswith("#")


def check_hba_line(block, line):
    tokens = line.split()
    if len(tokens) < 4:
        raise Refused(f"hba block {block['name']}: {line!r} has fewer than four fields")
    if tokens[0] not in block["types"]:
        raise Refused(f"hba block {block['name']}: {line!r} is not a {' or '.join(block['types'])} line")
    if "trust" in tokens:
        raise Refused(f"hba block {block['name']}: {line!r} names trust")
    if tokens[0] == "local" and tokens[1] == "all" and tokens[2] == "all":
        raise Refused(f"hba block {block['name']}: {line!r} is a local line for database all and user all")


def check_ident_line(line):
    if len(line.split()) != 3:
        raise Refused(f"ident line {line!r} is not MAP SYSTEM-USER PG-USER")


def check_spec(spec):
    names = [b["name"] for b in spec.get("hba_blocks", [])]
    if len(set(names)) != len(names) or IDENT_BLOCK in names:
        raise Refused(f"hba block names must be distinct and not {IDENT_BLOCK!r}: {names}")
    for block in spec.get("hba_blocks", []):
        if not re.fullmatch(r"[a-z0-9-]+", block["name"]):
            raise Refused(f"hba block name {block['name']!r}: lower-case letters, digits and - only")
        for line in block["lines"]:
            check_hba_line(block, line)
    for line in spec.get("ident_lines", []):
        check_ident_line(line)


def strip_blocks(lines, names):
    """The lines outside every named block; refuses an unclosed or nested block."""
    out, inside = [], None
    begins = {begin(n): n for n in names}
    for line in lines:
        s = line.strip()
        if inside is None:
            if s in begins:
                inside = begins[s]
            else:
                out.append(line)
        elif s == end(inside):
            inside = None
        elif s in begins:
            raise Refused(f"block {begins[s]} begins inside block {inside}")
    if inside is not None:
        raise Refused(f"block {inside} has no END line")
    return out


def known_names(lines, extra):
    """Every block name the file carries, so a block dropped from SPEC is taken out too."""
    names = set(extra)
    for line in lines:
        m = re.fullmatch(r"# --- BEGIN goat ([a-z0-9-]+) ---", line.strip())
        if m:
            names.add(m.group(1))
    return names


def render_hba(text, blocks):
    """pg_hba.conf with each block above its anchor; returns (text, {name: (first, last, anchor) line numbers})."""
    lines = text.splitlines()
    lines = strip_blocks(lines, known_names(lines, [b["name"] for b in blocks]))
    for block in blocks:
        if not block["lines"]:
            continue
        anchor = re.compile(block["anchor"])
        at = next((i for i, l in enumerate(lines) if anchor.search(l)), None)
        if at is None:
            raise Refused(f"hba block {block['name']}: no line matches {block['anchor']!r} to put it above")
        lines[at:at] = [begin(block["name"])] + list(block["lines"]) + [end(block["name"])]
    where = {}
    for block in blocks:
        if not block["lines"]:
            continue
        first = lines.index(begin(block["name"])) + 2
        last = lines.index(end(block["name"]))
        anchor = re.compile(block["anchor"])
        anchor_at = next(i for i in range(last, len(lines)) if anchor.search(lines[i])) + 1
        where[block["name"]] = (first, last, anchor_at)
    return ("\n".join(lines) + "\n") if lines else "", where


def render_ident(text, ident_lines):
    lines = strip_blocks(text.splitlines(), [IDENT_BLOCK])
    while lines and not lines[-1].strip():
        lines.pop()
    if ident_lines:
        lines += ["", begin(IDENT_BLOCK)] + list(ident_lines) + [end(IDENT_BLOCK)]
    return ("\n".join(lines) + "\n") if lines else ""


def has_blocks(text):
    return any(re.fullmatch(r"# --- BEGIN goat [a-z0-9-]+ ---", l.strip()) for l in text.splitlines())


def check_loaded(rules, ident_errors, where, hba_lines_by_block):
    """rules: [(line_number, error)] from pg_hba_file_rules; the messages of every failed check."""
    problems = [f"pg_hba.conf line {n}: {e}" for n, e in rules if e]
    problems += [f"pg_ident.conf: {e}" for e in ident_errors]
    loaded = {n for n, e in rules if not e}
    for name, (first, last, anchor_at) in where.items():
        numbers = [first + i for i, l in enumerate(hba_lines_by_block[name]) if is_rule(l)]
        missing = [n for n in numbers if n not in loaded]
        if missing:
            problems.append(f"hba block {name}: lines {missing} are not loaded rules")
        if anchor_at not in loaded:
            problems.append(f"hba block {name}: its anchor (line {anchor_at}) is not a loaded rule")
        elif numbers and max(numbers) >= anchor_at:
            problems.append(f"hba block {name}: not above its anchor (line {anchor_at})")
    return problems


# --- the container ------------------------------------------------------------

def docker(*args, stdin=None):
    r = subprocess.run(["docker", *args], input=stdin, capture_output=True, text=True)
    if r.returncode != 0:
        raise Refused(f"docker {' '.join(args[:3])} ...: {r.stderr.strip()}")
    return r.stdout


def psql(container, sql):
    return docker("exec", "-u", "postgres", container, "psql", "-X", "-U", "postgres",
                  "-d", "postgres", "-qtA", "-F", "\t", "-c", sql)


def read_file(container, path):
    return docker("exec", "-u", "0", container, "sh", "-c", 'if [ -e "$1" ]; then cat "$1"; fi', "sh", path)


def write_file(container, path, text):
    docker("exec", "-i", "-u", "0", container, "sh", "-c", 'cat > "$1"', "sh", path, stdin=text)


def main(argv):
    if len(argv) != 3:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        return 2
    container = argv[1]
    try:
        spec = json.loads(base64.b64decode(argv[2]))
        blocks = spec.get("hba_blocks", [])
        ident_lines = spec.get("ident_lines", [])
        check_spec(spec)
        hba_path = psql(container, "SHOW hba_file").strip()
        ident_path = psql(container, "SHOW ident_file").strip()
        hba_old, ident_old = read_file(container, hba_path), read_file(container, ident_path)
        wanted = any(b["lines"] for b in blocks) or bool(ident_lines)
        if not wanted and not has_blocks(hba_old) and not has_blocks(ident_old):
            print(json.dumps({"hba_changed": False, "ident_changed": False}))
            return 0
        hba_new, where = render_hba(hba_old, blocks)
        ident_new = render_ident(ident_old, ident_lines)
        hba_changed, ident_changed = hba_new != hba_old, ident_new != ident_old
        if hba_changed:
            write_file(container, hba_path, hba_new)
        if ident_changed:
            write_file(container, ident_path, ident_new)
        if hba_changed or ident_changed:
            psql(container, "SELECT pg_reload_conf()")
        rules = []
        for row in psql(container, "SELECT line_number, coalesce(error, '') FROM pg_hba_file_rules "
                                   "WHERE file_name = current_setting('hba_file')").splitlines():
            n, _, e = row.partition("\t")
            rules.append((int(n), e))
        ident_errors = [e for e in psql(container, "SELECT error FROM pg_ident_file_mappings "
                                                   "WHERE error IS NOT NULL").splitlines() if e]
        problems = check_loaded(rules, ident_errors, where, {b["name"]: b["lines"] for b in blocks})
        if problems:
            raise Refused("; ".join(problems))
    except Refused as e:
        print(f"postgres-a-hba: {container}: {e}", file=sys.stderr)
        return 1
    print(json.dumps({"hba_changed": hba_changed, "ident_changed": ident_changed}))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
