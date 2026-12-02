#!/usr/bin/env python3
"""ops/e2e/vm/founder.sh --then overlay: a machine of a private overlay's type joins
the joining site (gate J26), with ops/e2e/vm/laptop-overlay.sh on the operator machine.

The leg's site edits are run here against the line the harness writes, and each
refusal the helper expects is tied to the words goatbuilder prints, so a change to
either breaks this test rather than a VM run."""
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "ops/e2e/vm" / ("found" + "er.sh")
HELPER = ROOT / "ops/e2e/vm/laptop-overlay.sh"
SITE_LINE = "    sites:\n      - {name: beta, role: joiner, joins: zagros, classes: {core: {}}}\n"


def run(cmd, cwd):
    return subprocess.run(["bash", "-c", cmd], cwd=cwd, capture_output=True, text=True, timeout=30)


class ThenOverlay(unittest.TestCase):
    src = SCRIPT.read_text()
    helper = HELPER.read_text()

    def block(self):
        b = self.src[self.src.index('if [ -z "$STOPPED" ] && [ "$THEN" = overlay ]; then'):]
        return b[:b.index("\nfi\n")]

    def test_the_leg_needs_a_joining_site(self):
        case = self.src[self.src.index('case "$THEN" in'):]
        case = case[:case.index("esac")]
        self.assertRegex(case, r'overlay\)\n\s+\[ -n "\$JSITE" \] \|\| die "--then overlay needs --joiner-site')
        self.assertIn("goat-processors or overlay", case)

    def test_the_class_is_declared_at_the_joining_site_before_the_first_join(self):
        b = self.block()
        self.assertLess(b.index("example-overlay: {}}}"), b.index('step "overlay-join-$n"'))
        line = next(l for l in b.splitlines() if "sed -i 's/^" in l and "example-overlay: {}}}" in l)
        cmd = re.search(r'on_laptop "(cd ~/goatcore && sed .*?goatbuilder\.yaml)"', line).group(1)
        cmd = (cmd.replace("$JSITE", "beta").replace("$NET", "zagros").replace("$CLASS", "core")
               .replace("\\$", "$").replace("cd ~/goatcore && ", ""))
        with tempfile.TemporaryDirectory() as d:
            f = Path(d) / "ops/goatbuilder/goatbuilder.yaml"
            f.parent.mkdir(parents=True)
            f.write_text(SITE_LINE)
            p = run(cmd, d)
            self.assertEqual(p.returncode, 0, p.stderr)
            self.assertEqual(f.read_text(), SITE_LINE.replace("{core: {}}", "{core: {}, example-overlay: {}}"))

    def test_the_known_types_probe_declares_its_class_on_that_line_and_puts_it_back(self):
        # join-node refuses a class its site does not declare (GB-247) before it looks
        # the type up, so the probe class is declared at the site for that one plan.
        b = self.helper[self.helper.index("CFG=ops/goatbuilder/goatbuilder.yaml"):]
        sed = next(l.strip() for l in b.splitlines() if l.strip().startswith('sed -i "s/^'))
        grep = next(l.strip() for l in b.splitlines() if l.strip().startswith('grep -q "^'))
        grep = grep[:grep.index(" || ")]
        with tempfile.TemporaryDirectory() as d:
            f = Path(d) / "ops/goatbuilder/goatbuilder.yaml"
            f.parent.mkdir(parents=True)
            grown = SITE_LINE.replace("{core: {}}", "{core: {}, example-overlay: {}}")
            f.write_text(grown)
            p = run(f'CFG=ops/goatbuilder/goatbuilder.yaml; SITE=beta\n{sed}\n{grep}', d)
            self.assertEqual(p.returncode, 0, p.stderr)
            self.assertEqual(f.read_text(), grown.replace("classes: {", "classes: {no-such-type: {}, "))
        self.assertIn('cp "$HOME/overlay-staged/goatbuilder.yaml" "$CFG"', b[:b.index("GB-247")])

    def test_each_refusal_the_helper_expects_is_what_goatbuilder_prints(self):
        src = {p: (ROOT / "crates/goatbuilder/src" / p).read_text() for p in ["source.rs", "joinnode.rs"]}
        expected = {
            # case: (code, words as the helper expects them, the source that prints them)
            "unreachable": ("GB-420", "(check: fetch)", "source.rs"),
            "missing": ("GB-420", "no tag rel/v9 fetched", "source.rs"),
            "unpinned": ("GB-374", "is pinned only by its signer", "source.rs"),
            "wrong-signer": ("GB-420", "is not signed by the ssh-ed25519 key", "source.rs"),
        }
        for case, (code, words, file) in expected.items():
            line = next(l for l in self.helper.splitlines() if l.strip().startswith(f"{case})"))
            self.assertIn(f"code={code}", line, case)
            self.assertIn(f'words="{words}"', line, case)
        s = src["source.rs"]
        self.assertIn('pub(crate) const TYPE_CODE: &str = "GB-420";', s)
        self.assertIn('(check: {check})', s)
        self.assertIn('no tag {tag} fetched with', s)
        self.assertIn('is pinned only by its signer', s)
        self.assertIn('is not signed by {}', s)
        self.assertIn('format!("the {kind} key', s)
        self.assertIn("is not the commit's content", s)
        self.assertIn("GB-430: join-node enrols a --class {} node only once its class declares the NetBird groups its node joins", src["joinnode.rs"])
        self.assertIn('expect GB-430 "only once its class declares the NetBird groups its node joins"', self.helper)
        self.assertIn('expect GB-420 "is not the commit\'s content"', self.helper)

    def test_the_record_names_what_is_not_run_and_why(self):
        b = self.block()
        self.assertIn("join-node phases 10 to 12, 14 and 15 and doctor --target for example-overlay", b)
        self.assertIn("GB-430", b)
        self.assertIn("STAND_INS+=(\"the overlay machine's line in the mesh inventory", b)
        self.assertLess(b.index("overlay-enrol-refused"), b.index("overlay-join-13"))


if __name__ == "__main__":
    unittest.main()
