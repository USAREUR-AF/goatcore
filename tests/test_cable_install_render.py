"""ops/bootstrap/cable-install/render.py: a value never breaks the rendered seed or late.sh.

A seed or late.sh that does not parse fails after the installer has erased the board's disk,
so every value either renders into a file that parses and holds it exactly, or is refused.
"""
import importlib.util
import subprocess
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
DIR = ROOT / "ops/bootstrap/cable-install"
spec = importlib.util.spec_from_file_location("cable_render", DIR / "render.py")
render_mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(render_mod)

ENV = {"HOST": "zagros-core-a", "USER_NAME": "deploy",
       "HASH": "$6$saltsalt$Zx0x1y2z3./AbCdEf"}
KEYS = ['ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExampleExampleExampleExampleExampleExam a "quoted" comment']
HOSTILE = "it's a \"pass\" $HOME `id` \\n; rm -rf / #"


def render(name: str, **env) -> str:
    return render_mod.render((DIR / name).read_text(), {**ENV, **env}, KEYS)


def find(node, key):
    if isinstance(node, dict):
        for k, v in node.items():
            if k == key:
                return v
            got = find(v, key)
            if got is not None:
                return got
    elif isinstance(node, list):
        for v in node:
            got = find(v, key)
            if got is not None:
                return got
    return None


class RenderTest(unittest.TestCase):
    def test_late_sh_parses_and_writes_the_passphrase_exactly(self):
        out = render("late.sh.tmpl", LUKS=HOSTILE)
        subprocess.run(["bash", "-n"], input=out, text=True, check=True)
        line = next(l for l in out.splitlines() if l.startswith("printf '%s' "))
        got = subprocess.run(["bash", "-c", line.split(" > ")[0]], capture_output=True, text=True, check=True)
        self.assertEqual(got.stdout, HOSTILE)

    def test_the_luks_seed_holds_the_passphrase_and_the_keys_exactly(self):
        doc = yaml.safe_load(render("user-data-luks.tmpl", LUKS=HOSTILE))
        self.assertEqual(find(find(doc, "storage"), "password"), HOSTILE)
        self.assertIn(KEYS[0], str(doc))

    def test_the_plain_seed_parses(self):
        doc = yaml.safe_load(render("user-data-plain.tmpl"))
        self.assertIsNotNone(doc)

    def test_values_the_seed_cannot_carry_are_refused(self):
        for env in ({"HOST": "a b"}, {"USER_NAME": "Root'"}, {"HASH": "plain"},
                    {"LUKS": ""}, {"LUKS": "two\nlines"}):
            with self.subTest(env=env):
                with self.assertRaises(ValueError):
                    render("user-data-luks.tmpl", **{"LUKS": "ok", **env})

    def test_a_bare_luks_placeholder_is_refused(self):
        with self.assertRaises(ValueError):
            render_mod.render("x=__LUKS__\n", {**ENV, "LUKS": "ok"}, KEYS)


if __name__ == "__main__":
    unittest.main()
