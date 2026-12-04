#!/usr/bin/env python3
"""ops/goatbuilder/teardown-plan.py walks the stand-up's graph with every edge
reversed (docs/design/goatbuilder-run-graph.md), as `goatbuilder teardown`
does: sequential takes the applied steps down in reverse plan order, maximum
speed takes phase 12 down in the reversed graph's waves, and the plan opens
with the drawing. The plan below is the one crates/goatbuilder/src/standup.rs's
test the_teardown_drawing_reverses_the_graph_in_each_mode_and_view draws, and
each expected drawing is that test's, byte for byte."""
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOL = ROOT / "ops/goatbuilder/teardown-plan.py"

PLAN = """goat-standup: site=z  group=z_hosts  profile=lan  (PLAN — nothing executes)

=== Phase 1 [GATE] config preflight (fail-closed) ===
    true

=== Phase 2 [A] host baseline + LUKS (this site's nodes only) ===
    true

=== Observability leg "host" [A ∥] observability host: baseline + LUKS, then utility (Forgejo) ===
    true
    (log: /s/h.log)

=== Phase 5 [A] mgmt-stack (site-bootstrap up to the account seed) ===
    true

=== Phase 12 [A] [internet] mesh CoreDNS (only if this site has a mesh zone) ===
    true

=== Phase 12 [A] portal (registry, certificate minting, grant rows) ===
    true

=== Phase 12 [A] onboarding intake front desk (public, ADR 1062 stage 1) ===
    true

=== Phase 12 [A] onboard-runner (auto-mint on approval, ADR 1062 stage 3) ===
    true

=== Phase 12 [A] grant-keyd (encryption key distribution) ===
    true

=== Phase 12 [A] notional pub/sub (synthetic vendors — opt-in via synth_vendors_enabled) ===
    true

=== join observability leg "host" before phase 12 ===

=== Phase 13 [GATE] acceptance suite (values derived from config) ===
    true

PLAN complete (lan profile). Remove --plan to execute.
"""

MAIN_SEQ = ["graph: teardown z, mode sequential, main stages", " 12 > 5 > obs-host > 2"]
MAIN_MAX = [
    "graph: teardown z, mode max-speed, main stages",
    " 12  notional pub/sub (synthetic vendors... (6 steps, 2 waves)",
    "  5  mgmt-stack (site-bootstrap up to the account seed)",
    "     obs-host: observability host: baseline + LUKS, then ut...",
    "  2  host baseline + LUKS (this site's nodes only)",
]
DETAIL_MAX = [
    "graph: teardown z, mode max-speed, detailed",
    " 12  wave 1: synth | grant-keyd | runner | intake | mesh-dns",
    " 12  wave 2: portal",
    "  5  mgmt-stack (site-bootstrap up to the account seed)",
    "     obs-host: observability host: baseline + LUKS, then ut...",
    "  2  host baseline + LUKS (this site's nodes only)",
]
DETAIL_SEQ = [
    "graph: teardown z, mode sequential, detailed",
    " 12  notional pub/sub (synthetic vendors - opt-in via synth...",
    " 12  grant-keyd (encryption key distribution)",
    " 12  onboard-runner (auto-mint on approval, ADR 1062 stage 3)",
    " 12  onboarding intake front desk (public, ADR 1062 stage 1)",
    " 12  portal (registry, certificate minting, grant rows)",
    " 12  [internet] mesh CoreDNS (only if this site has a mesh ...",
    "  5  mgmt-stack (site-bootstrap up to the account seed)",
    "     obs-host: observability host: baseline + LUKS, then ut...",
    "  2  host baseline + LUKS (this site's nodes only)",
]


class TeardownDraw(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.plan = Path(cls.tmp.name) / "plan.txt"
        cls.plan.write_text(PLAN)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def run_tool(self, *args):
        return subprocess.run(["python3", str(TOOL), "z", "--plan-file", str(self.plan), *args], capture_output=True, text=True)

    def drawing(self, mode, view):
        r = self.run_tool("--mode", mode, "--graph", view)
        self.assertIn(r.returncode, (0, 3), r.stdout + r.stderr)
        lines = r.stdout.splitlines()
        self.assertIn("", lines, r.stdout)
        return lines[: lines.index("")]

    def headers(self, *args):
        return [l for l in self.run_tool(*args).stdout.splitlines() if l.startswith("=== Teardown of ")]

    def test_main_stages_sequential(self):
        self.assertEqual(self.drawing("sequential", "main"), MAIN_SEQ)

    def test_main_stages_max_speed(self):
        self.assertEqual(self.drawing("max-speed", "main"), MAIN_MAX)

    def test_detailed_max_speed(self):
        self.assertEqual(self.drawing("max-speed", "detailed"), DETAIL_MAX)

    def test_detailed_sequential(self):
        self.assertEqual(self.drawing("sequential", "detailed"), DETAIL_SEQ)

    def test_sequential_is_the_default_and_keeps_reverse_plan_order(self):
        self.assertEqual(self.headers(), self.headers("--mode", "sequential"))
        self.assertEqual(
            [h.split(" ===")[0][len("=== Teardown of "):][:26] for h in self.headers()],
            ["phase 12 [A] notional pub/", "phase 12 [A] grant-keyd (e", "phase 12 [A] onboard-runne",
             "phase 12 [A] onboarding in", "phase 12 [A] portal (regis", "phase 12 [A] [internet] me",
             "phase 5 [A] mgmt-stack (si", 'observability leg "host" [', "phase 2 [A] host baseline "],
        )

    def test_max_speed_takes_portal_down_after_every_step_that_needs_it(self):
        heads = self.headers("--mode", "max-speed")
        self.assertEqual(sorted(heads), sorted(self.headers()), "the same steps in both modes")
        at = lambda s: next(i for i, h in enumerate(heads) if s in h)
        self.assertLess(at("mesh CoreDNS"), at("portal (registry"))
        for s in ("onboarding intake", "onboard-runner", "grant-keyd", "notional pub/sub"):
            self.assertLess(at(s), at("portal (registry"))

    def test_the_commands_run_in_the_order_the_plan_prints(self):
        r = self.run_tool("--mode", "max-speed", "--services", "--from", "12", "--commands")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        comps = [c.split("teardown_component=")[1].split()[0] for c in r.stdout.splitlines() if "teardown_component=" in c]
        self.assertEqual(comps.index("goat-zenoh-portal"), len(comps) - 1, comps)

    def test_an_unknown_mode_is_refused(self):
        r = self.run_tool("--mode", "fast")
        self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
        self.assertIn("--mode", r.stderr)


if __name__ == "__main__":
    unittest.main()
