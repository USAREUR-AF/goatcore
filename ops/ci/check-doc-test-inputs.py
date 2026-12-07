#!/usr/bin/env python3
"""check-doc-test-inputs.py: a Markdown file that a test reads counts as code.

ci.yml's `changes` job classes each changed path with its shell function
`is_doc`. An entry of the merge queue that changes only documents skips the
build and test jobs, and the push run on main does not run them again. A test
that reads a Markdown file under docs/ makes that file a test input: if
`is_doc` called it a document, a change to it would reach main with the test
that reads it never run. `is_doc` answers `no` for every path listed in
ops/ci/doc-test-inputs.txt; this guard keeps that list complete.

What counts as a test naming a document: a docs/**/*.md path, written as one
string, in
  - a Python file under a tests/ directory or named test_*.py / *_test.py,
    outside its docstrings and comments;
  - a Rust file under a tests/ directory, or a Rust source file after its
    first #[cfg(test)], outside comments;
  - a Go *_test.go file, or a .bats / .sh file under a tests/ directory,
    outside comments.
Each such path that exists in the tree must classify `no` under the `is_doc`
in ci.yml, run as written there.

Usage:
  ops/ci/check-doc-test-inputs.py              # verdict, exit 1 on a gap
  ops/ci/check-doc-test-inputs.py --self-test
"""
from __future__ import annotations

import ast
import os
import re
import subprocess
import sys
import textwrap

CI = ".github/workflows/ci.yml"
LIST = "ops/ci/doc-test-inputs.txt"
DOC = re.compile(r"docs/[A-Za-z0-9_./-]+\.md")
SLASH_COMMENT = re.compile(r"^\s*(//|/\*|\*)")
HASH_COMMENT = re.compile(r"^\s*#")


def in_tests_dir(path: str) -> bool:
    return path.startswith("tests/") or "/tests/" in path


def kind(path: str) -> str | None:
    """Which reader rules apply to a tracked file, or None if it is no test source."""
    base = os.path.basename(path)
    if path.endswith(".py") and (in_tests_dir(path) or base.startswith("test_") or base.endswith("_test.py")):
        return "py"
    if path.endswith(".rs"):
        return "rs-test" if in_tests_dir(path) else "rs-src"
    if path.endswith("_test.go"):
        return "slash"
    if path.endswith((".bats", ".sh")) and in_tests_dir(path):
        return "hash"
    return None


def python_strings(text: str) -> list[str]:
    """Every string literal of a Python file except its docstrings."""
    try:
        tree = ast.parse(text)
    except SyntaxError:
        return [l for l in text.splitlines() if not HASH_COMMENT.match(l)]
    docstrings = set()
    for node in ast.walk(tree):
        if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
            body = node.body
            if body and isinstance(body[0], ast.Expr) and isinstance(body[0].value, ast.Constant) and isinstance(body[0].value.value, str):
                docstrings.add(id(body[0].value))
    return [n.value for n in ast.walk(tree) if isinstance(n, ast.Constant) and isinstance(n.value, str) and id(n) not in docstrings]


def named(path: str, text: str) -> set[str]:
    """The docs/**/*.md paths a test source names outside comments and docstrings."""
    k = kind(path)
    if k is None:
        return set()
    if k == "py":
        chunks = python_strings(text)
    else:
        if k == "rs-src":
            at = text.find("#[cfg(test)]")
            if at < 0:
                return set()
            text = text[at:]
        comment = HASH_COMMENT if k == "hash" else SLASH_COMMENT
        chunks = [l for l in text.splitlines() if not comment.match(l)]
    return {m for c in chunks for m in DOC.findall(c)}


def is_doc_function(ci_text: str) -> str:
    """The `is_doc` shell function as ci.yml writes it, dedented."""
    lines = ci_text.splitlines()
    for i, l in enumerate(lines):
        if l.strip() == "is_doc() {":
            indent = l[: len(l) - len(l.lstrip())]
            for j in range(i + 1, len(lines)):
                if lines[j] == indent + "}":
                    return textwrap.dedent("\n".join(lines[i : j + 1]))
    raise SystemExit(f"check-doc-test-inputs: no is_doc() function found in {CI}")


def classify(function: str, paths: list[str]) -> dict[str, str]:
    """Run is_doc on each path with bash; returns path -> yes|no."""
    script = function + '\nwhile IFS= read -r p; do printf "%s\\t%s\\n" "$(is_doc "$p")" "$p"; done\n'
    out = subprocess.run(["bash", "-c", script], input="\n".join(paths) + "\n", capture_output=True, text=True, check=True).stdout
    return {p: d for d, p in (l.split("\t", 1) for l in out.splitlines() if l)}


def gaps(sources: dict[str, str], exists, function: str) -> list[str]:
    readers: dict[str, list[str]] = {}
    for path, text in sorted(sources.items()):
        for d in named(path, text):
            if exists(d):
                readers.setdefault(d, []).append(path)
    answers = classify(function, sorted(readers))
    return [f"{d}  (named by {', '.join(readers[d])})" for d in sorted(readers) if answers.get(d) != "no"]


def self_test() -> int:
    function = textwrap.dedent('''\
        is_doc() {
          if grep -qxF "$1" LISTFILE; then echo no; return; fi
          case "$1" in
            docs/reference/*) echo no ;;
            *.md) echo yes ;;
            *) echo no ;;
          esac
        }''')
    import tempfile
    with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as fh:
        fh.write("docs/design/listed.md\n")
    function = function.replace("LISTFILE", fh.name)
    real = {"docs/design/a.md", "docs/design/listed.md", "docs/reference/r.md"}
    cases = [
        ({"tests/test_x.py": 'P = ROOT / "docs/design/a.md"\n'}, 1, "a Python test that names a document fails"),
        ({"tests/test_x.py": '"""Covers docs/design/a.md."""\n'}, 0, "a module docstring is not a read"),
        ({"tests/test_x.py": 'def f():\n    """See docs/design/a.md."""\n'}, 0, "a function docstring is not a read"),
        ({"tests/test_x.py": '# docs/design/a.md\nx = 1\n'}, 0, "a Python comment is not a read"),
        ({"tests/test_x.py": 'P = "docs/design/listed.md"\n'}, 0, "a listed path passes"),
        ({"tests/test_x.py": 'P = "docs/reference/r.md"\n'}, 0, "a path is_doc already calls code passes"),
        ({"tests/test_x.py": 'P = "docs/design/gone.md"\n'}, 0, "a path that names no real file passes"),
        ({"ops/x/test_y.py": 'P = "docs/design/a.md"\n'}, 1, "a test_*.py outside tests/ is a reader"),
        ({"ops/x/y.py": 'P = "docs/design/a.md"\n'}, 0, "a Python file that is no test is not a reader"),
        ({"crates/c/src/lib.rs": 'const H: &str = "docs/design/a.md";\n'}, 0, "Rust before #[cfg(test)] is not a reader"),
        ({"crates/c/src/lib.rs": 'x\n#[cfg(test)]\nmod t { fn f() { read("docs/design/a.md"); } }\n'}, 1, "Rust after #[cfg(test)] is a reader"),
        ({"crates/c/src/lib.rs": '#[cfg(test)]\n/// docs/design/a.md\n'}, 0, "a Rust comment is not a read"),
        ({"crates/c/tests/t.rs": 'read("docs/design/a.md");\n'}, 1, "a Rust integration test is a reader"),
        ({"ops/m/x_test.go": 'p := "../../docs/design/a.md"\n'}, 1, "a Go test is a reader"),
        ({"tests/x.bats": 'grep foo docs/design/a.md\n'}, 1, "a bats test is a reader"),
        ({"tests/x.bats": '# docs/design/a.md\n'}, 0, "a bats comment is not a read"),
        ({"tests/README.md": '[a](../docs/design/a.md)\n'}, 0, "a Markdown file is not a reader"),
    ]
    bad = 0
    for sources, want, name in cases:
        got = len(gaps(sources, lambda p: p in real, function))
        ok = (got > 0) == bool(want)
        print(("ok    " if ok else "FAIL  ") + name)
        bad += not ok
    real_function = is_doc_function(open(CI, encoding="utf-8").read())
    for p, want in (("docs/design/x.md", "yes"), ("crates/a/src/b.rs", "no")):
        got = classify(real_function, [p]).get(p)
        ok = got == want
        print(("ok    " if ok else "FAIL  ") + f"ci.yml's is_doc classes {p} as {want}")
        bad += not ok
    os.unlink(fh.name)
    total = len(cases) + 2
    print(f"{total - bad} passed, {bad} failed")
    return 1 if bad else 0


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    tracked = subprocess.check_output(["git", "ls-files"], text=True).split("\n")
    sources = {}
    for f in tracked:
        if f and kind(f) and os.path.isfile(f):
            with open(f, encoding="utf-8", errors="replace") as fh:
                sources[f] = fh.read()
    with open(CI, encoding="utf-8") as fh:
        function = is_doc_function(fh.read())
    found = gaps(sources, os.path.isfile, function)
    if found:
        print(f"REFUSED: tests name {len(found)} Markdown file(s) that is_doc in {CI} classes as documents:")
        print("\n".join("  " + g for g in found))
        print(f"Add each path to {LIST}.")
        return 1
    print(f"ok: every docs/**/*.md path a test names classifies as code under is_doc ({len(sources)} test sources read)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
