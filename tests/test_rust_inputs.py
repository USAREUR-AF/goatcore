"""ci.yml's Rust jobs' inputs, derived by ops/ci/rust-inputs.py, name every file they read.

The derivation is ops/ci/goatbuilder-pr-inputs.py's, applied to the `rust`,
`rust-build` and `rust-test` jobs. These tests check its output against scans
of the Rust sources made here, independently of it: every `include_str!`,
`include_bytes!` and `include!` target and every tracked file a string literal
names under ops/, docs/ or .github/ must be an input. A fixture tree checks the
rules: both workspaces, `--workspace`, `cd DIR && cargo`, nextest archives,
walks of the repository root, and the calls whose strings name no file read.
"""

import importlib.util
import posixpath
import re
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "ops/ci/rust-inputs.py"


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


CP = load("changed_paths", ROOT / "ops/ci/changed-paths.py")
INCLUDE = re.compile(r'\binclude(?:_str|_bytes)?!\s*\(\s*"([^"]+)"')
NAMED = re.compile(r'"((?:\.\./)*(?:ops|docs|\.github)/[^"\s]+)"')


def write_tree(r: Path, files: dict) -> None:
    for rel, text in files.items():
        (r / rel).parent.mkdir(parents=True, exist_ok=True)
        (r / rel).write_text(text)


class RustInputs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.out = subprocess.run([sys.executable, str(SCRIPT)], capture_output=True, text=True, check=True).stdout.split()
        cls.files = set(subprocess.run(["git", "-C", str(ROOT), "ls-files"], capture_output=True, text=True, check=True).stdout.split())
        # Every crate the jobs build: each workspace member and each crate directory printed whole.
        crates = set()
        for ws in ("", "crates"):
            t = tomllib.loads((ROOT / ws / "Cargo.toml").read_text())
            crates |= {posixpath.normpath(posixpath.join(ws, m)) for m in t["workspace"]["members"]}
        crates |= {p[:-3] for p in cls.out if p.endswith("/**") and p[:-3] + "/Cargo.toml" in cls.files}
        cls.crates = sorted(crates, key=len, reverse=True)
        cls.sources = sorted(f for f in cls.files if f.endswith(".rs") and any(f.startswith(c + "/") for c in crates))

    def starts(self, p):
        return bool(CP.matches([p], self.out))

    def crate_of(self, f):
        return next(c for c in self.crates if f.startswith(c + "/"))

    def test_the_known_inputs_are_derived(self):
        for p in (
            ".github/workflows/ci.yml",                       # the jobs' own definition
            "Cargo.lock", "crates/Cargo.lock",                # both workspaces
            "goat-relay/src/main.rs", "goat-relay-protocol/Cargo.toml",
            "crates/goat-cli/Cargo.toml", "crates/goatbuilder/tests/flows.rs",
            "vendor/zenoh-link-tls/Cargo.toml",               # a [patch] copy crates/Cargo.lock builds
            "ops/provenance/Cargo.toml",                      # a workspace root above a path dependency
            "ops/tutorials/check.sh",                         # the tutorials' rehearsals step
            "ops/ci/check-i18n-embed-fl-floor.sh",            # the i18n floor step
            "ops/ci/install-cargo-nextest.sh",                # rust-build
            "ops/relay-auth-probe/src/main.rs",               # event_protos.rs walks the root for .rs
            "docs/tutorials/00-goatlite.md",
            "ops/errors/catalog.yaml",
        ):
            self.assertTrue(self.starts(p), p)
        for p in (
            "signal-server/go.mod",                           # Go
            "terraform/modules/boundary-host/main.tf",        # no Rust source names it
            ".github/workflows/codeql.yml",                   # update.rs reads two named workflows only
            "README.md",                                      # a name joined onto a temporary checkout
            "tests/test_rpi_flash.py",
        ):
            self.assertFalse(self.starts(p), p)
        self.assertNotIn("ops/**", self.out)
        self.assertNotIn("docs/**", self.out)
        self.assertNotIn("**", self.out)

    def test_every_included_file_is_an_input(self):
        missed, outside = [], 0
        for f in self.sources:
            for m in INCLUDE.finditer((ROOT / f).read_text()):
                p = posixpath.normpath(posixpath.join(posixpath.dirname(f), m.group(1)))
                if p not in self.files:
                    continue
                outside += not p.startswith(self.crate_of(f) + "/")
                if not self.starts(p):
                    missed.append(f"{f}: {p}")
        self.assertGreater(outside, 20)
        self.assertEqual(missed, [])

    def test_every_file_a_literal_names_is_an_input(self):
        missed, named = [], set()
        for f in self.sources:
            text = "\n".join(line for line in (ROOT / f).read_text().splitlines() if not line.lstrip().startswith("//"))
            for m in NAMED.finditer(text):
                s = m.group(1)
                p = posixpath.normpath(posixpath.join(self.crate_of(f), s)) if s.startswith("..") else s
                if p in self.files:
                    named.add(p)
                    if not self.starts(p):
                        missed.append(f"{f}: {p}")
        self.assertGreater(len(named), 100)
        self.assertEqual(sorted(set(missed)), [])

    def test_follows_both_workspaces_and_the_calls_that_read(self):
        with tempfile.TemporaryDirectory() as d:
            r = Path(d)
            write_tree(r, {
                ".github/workflows/ci.yml":
                    "jobs:\n  rust:\n    steps:\n"
                    "      - run: cargo test --workspace --locked\n"
                    "      - working-directory: tools\n        run: cargo build --workspace --locked\n"
                    "  rust-build:\n    steps:\n"
                    "      - run: (cd tools && cargo nextest archive --workspace --archive-file a.tar.zst)\n"
                    "  go:\n    steps:\n      - run: bash ops/go-only.sh\n",
                "Cargo.toml": "[workspace]\nmembers = [\"relay\"]\n",
                "Cargo.lock": "",
                "clippy.toml": "",
                "relay/Cargo.toml": "[package]\nname = \"relay\"\n",
                "relay/src/lib.rs": "",
                "tools/Cargo.toml": "[workspace]\nmembers = [\"cli\"]\n",
                "tools/Cargo.lock": "",
                "tools/cli/Cargo.toml": "[package]\nname = \"cli\"\n",
                "tools/cli/src/main.rs":
                    "const RE: &str = r\"\\(\"; fn f() { Regex::new(r\"(\\(\"); read(\"ops/after.yaml\"); }\n"
                    "fn g(p: &str) -> bool { p.starts_with(\"ops/prefix/\") }\n"
                    "fn h() { fs::remove_file(\"ops/gone.yaml\"); eprintln!(\"see docs/guide.md for the steps\"); read(\"docs/read.md\"); }\n",
                "tools/cli/tests/walk.rs":
                    "fn repo_root() -> PathBuf { Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../..\") }\n"
                    "fn walk(d: &Path, out: &mut Vec<PathBuf>) { for e in fs::read_dir(d) { if p.extension().is_some_and(|x| x == \"proto\") {} } }\n"
                    "fn t() { let root = repo_root(); walk(&root, &mut v); }\n"
                    "fn u() { let checkout = tmp.path(); fs::remove_file(checkout.join(\"TOP.md\")); checkout.join(\"NOTE.md\"); }\n"
                    "fn w() { for (svc, role) in [(\"proto\", \"a\")] {} root.join(x); }\n",
                "tools/cli/tests/crate_walk.rs":
                    "fn t() { let root = Path::new(env!(\"CARGO_MANIFEST_DIR\")); read_dir(root.join(\"docs\")); }\n",
                "ops/after.yaml": "", "ops/prefix/x.yaml": "", "ops/go-only.sh": "", "ops/gone.yaml": "",
                "docs/guide.md": "", "docs/read.md": "",
                "proto/a.proto": "", "docs/x.md": "", "TOP.md": "", "NOTE.md": "",
            })
            ri = load("rust_inputs_fixture", SCRIPT)
            out = sorted(ri.derive(r))

            def starts(p):
                return bool(CP.matches([p], out))
            for p in ("relay/src/lib.rs", "Cargo.lock", "tools/cli/src/main.rs", "tools/Cargo.lock",
                      "ops/after.yaml",       # after a pattern holding `\(`: brackets in strings are not counted
                      "proto/a.proto",        # walk(&root) with root = repo_root(): every .proto
                      "docs/read.md",         # a document the code opens
                      ".github/workflows/ci.yml"):
                self.assertTrue(starts(p), p)
            for p in ("ops/go-only.sh",       # another job's step
                      "clippy.toml",          # no step runs clippy
                      "ops/prefix/x.yaml",    # a prefix compared, not read
                      "ops/gone.yaml",        # a file removed, not read
                      "docs/guide.md",        # a document named in a message
                      "TOP.md", "NOTE.md",    # removed from, or joined onto, a temporary directory
                      "docs/x.md"):           # the crate's own docs/, under the crate
                self.assertFalse(starts(p), p)
            self.assertNotIn("proto/**", out)  # a tuple in a loop is not a list of directories walked

    def test_not_run_leaves_a_path_out_only_where_its_file_names_it(self):
        ri = load("rust_inputs_table", SCRIPT)
        for (path, by), why in ri.NOT_RUN.items():
            self.assertIn(by, self.files, by)
            self.assertIn(path.split("*")[0].rstrip("/"), (ROOT / by).read_text(), (path, by))
            self.assertTrue(why.strip(), (path, by))


if __name__ == "__main__":
    unittest.main()
