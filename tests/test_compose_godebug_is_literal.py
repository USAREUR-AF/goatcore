"""A compose file's GODEBUG is a literal value, never supplied by configuration.

A compose file's GODEBUG replaces the image's, and Go applies it one key at a
time, so it decides whether a Go FIPS service keeps fips140=only
(docs/design/validated-encryption-every-hop.md row 8). The value must be
readable where it is written: an interpolated value (`GODEBUG=${X}`), a Jinja
expression or block in a `.yml.j2` template, or a name with no value (list form
`- GODEBUG`, or map form `GODEBUG:` with nothing after it, which compose takes
from the shell's environment) lets a deployment's configuration set
`fips140=on` or drop `fips140` without any file in the tree saying so.

The rule covers every service in every compose file under ops/ (YAML, Jinja and
.tmpl templates). A compose file names most images by interpolation
(`image: ${SIGNAL_SERVER_IMAGE:?}`), so it cannot show which services run a Go
FIPS image; no service in the tree needs a GODEBUG from configuration.

A line that mentions GODEBUG and is not a comment must be a list entry
`- GODEBUG=<value>` or a map entry `GODEBUG: <value>`, quoted or not, whose value
holds no `$`, `{{` or `{%` and is not a block scalar (`|`, `>`).

Run: python3 tests/test_compose_godebug_is_literal.py
"""
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
SUFFIXES = (".yml", ".yaml", ".yml.j2", ".yml.tmpl")
LIST_FORM = re.compile(r"""^\s*-\s*(["']?)GODEBUG(?:=(?P<v>.*?))?\1\s*(?:\s#.*)?$""")
MAP_FORM = re.compile(r"""^\s*(["']?)GODEBUG\1\s*:(?P<v>.*?)\s*(?:\s#.*)?$""")
NOT_LITERAL = ("$", "{{", "{%")


def compose_files():
    for p in sorted((ROOT / "ops").rglob("*compose*")):
        if p.is_file() and p.name.endswith(SUFFIXES):
            yield p


def refusals(text):
    """(line number, line, reason) for each GODEBUG that is not a literal value."""
    out = []
    for no, line in enumerate(text.splitlines(), 1):
        if "GODEBUG" not in line:
            continue
        s = line.strip()
        if s.startswith("#") or (s.startswith("{#") and s.endswith("#}")):
            continue
        m = LIST_FORM.match(line)
        if m:
            v = m.group("v")
            if v is None:
                out.append((no, s, "no value: compose takes it from the shell's environment"))
                continue
        else:
            m = MAP_FORM.match(line)
            if not m:
                out.append((no, s, "not a `- GODEBUG=<value>` or `GODEBUG: <value>` entry"))
                continue
            v = m.group("v").strip()
            if v in ("", "~", "null"):
                out.append((no, s, "no value: compose takes it from the shell's environment"))
                continue
            if v[0] in "|>":
                out.append((no, s, "a block scalar, not a value on its line"))
                continue
        if any(t in v for t in NOT_LITERAL):
            out.append((no, s, "supplied by interpolation or a template expression"))
    return out


class ComposeGodebugIsLiteral(unittest.TestCase):
    def test_every_compose_godebug_is_a_literal(self):
        files = list(compose_files())
        self.assertGreater(len(files), 0)
        found = ["%s:%d %s (%s)" % (p.relative_to(ROOT), no, s, why)
                 for p in files for no, s, why in refusals(p.read_text())]
        self.assertEqual(found, [], "a compose GODEBUG must be written as a literal value")

    def test_the_godebug_lines_in_the_tree_are_read(self):
        # Each compose file that sets GODEBUG today is scanned, and its value
        # replaced by an interpolation is refused.
        for rel in ("ops/compose/mgmt-host/docker-compose.yml",
                    "ops/compose/relay-health-standalone/docker-compose.public.yml",
                    "ops/netbird-loadtest/stack/compose.yml"):
            p = ROOT / rel
            self.assertIn(p, list(compose_files()), rel)
            text = p.read_text()
            self.assertIn("GODEBUG=multipathtcp=0", text, rel)
            self.assertEqual(refusals(text), [], rel)
            bad = text.replace("GODEBUG=multipathtcp=0", "GODEBUG=${SIGNAL_GODEBUG:-multipathtcp=0}")
            self.assertTrue(refusals(bad), rel)

    def test_each_form(self):
        literal = (
            "services:\n"
            "  a:\n"
            "    environment:\n"
            "      - GODEBUG=multipathtcp=0\n"
            "      - \"GODEBUG=multipathtcp=0,fips140=only\"\n"
            "      - GODEBUG=multipathtcp=0  # MPTCP off\n"
            "  b:\n"
            "    environment:\n"
            "      GODEBUG: multipathtcp=0\n"
            "      'GODEBUG': \"multipathtcp=0\"\n"
            "      # GODEBUG=${COMMENTED_OUT}\n"
            "{# GODEBUG: {{ commented_out }} #}\n"
        )
        self.assertEqual(refusals(literal), [])
        for line in (
            "      - GODEBUG=${TRAEFIK_GODEBUG}",
            "      - GODEBUG=$TRAEFIK_GODEBUG",
            "      - \"GODEBUG=multipathtcp=0,${EXTRA}\"",
            "      - GODEBUG={{ traefik_godebug }}",
            "      - GODEBUG={% if fips %}fips140=only{% endif %}",
            "      - GODEBUG",
            "      - \"GODEBUG\"",
            "      GODEBUG: ${TRAEFIK_GODEBUG:-multipathtcp=0}",
            "      GODEBUG: \"multipathtcp=0, {{ extra }}\"",
            "      GODEBUG:",
            "      GODEBUG: ~",
            "      GODEBUG: >-",
            "    environment: {GODEBUG: fips140=on}",
        ):
            self.assertEqual(len(refusals("services:\n  a:\n    environment:\n" + line + "\n")), 1, line)


if __name__ == "__main__":
    unittest.main()
