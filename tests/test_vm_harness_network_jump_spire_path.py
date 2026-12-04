#!/usr/bin/env python3
"""ops/e2e/vm/founder.sh: with --then network-jump the founder's SPIRE server has a path.

join-node's network-jump plan gives the machine a SPIRE agent that attests to its
site's own server, and refuses the plan when the server's attestation port has no
path that tasks/server-bind.yml accepts (GB-490, ADR 1164). The harness declares the
LAN path in the founder's group_vars before the founder's own setup, so the server
binds there from the start: the box's LAN address, which the jump box shares. The
step that writes it is run here, as the harness writes it, with and without the leg."""
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "ops/e2e/vm" / ("found" + "er.sh")
BOX_ADDR = "10.88.0.2"


class NetworkJumpSpirePath(unittest.TestCase):
    def path_step(self, then):
        lines = [l for l in SCRIPT.read_text().splitlines()
                 if "spire_server_bind_address" in l and "on_laptop" in l]
        self.assertEqual(len(lines), 1, "one step declares the founder's SPIRE path")
        cmd = re.sub(r'on_laptop "(.*)"', r'bash -c "\1"', lines[0].strip())
        return cmd.replace("~/goatcore", ".").replace("${NET}", "zagros").replace("$THEN", then)

    def run_step(self, then):
        with tempfile.TemporaryDirectory() as d:
            gv = Path(d) / "ops/ansible/group_vars/zagros_hosts"
            gv.mkdir(parents=True)
            (gv / "zz-vm-founder.yml").write_text('netbird_version: "0.0.0"\n')
            p = subprocess.run(["bash", "-c", self.path_step(then)], cwd=d, capture_output=True, text=True, timeout=30)
            self.assertEqual(p.returncode, 0, p.stderr)
            return (gv / "zz-vm-founder.yml").read_text()

    def test_with_the_leg_the_server_binds_on_the_boxs_lan_address(self):
        text = self.run_step("network-jump")
        values = dict(l.split(": ", 1) for l in text.splitlines())
        addr = values["spire_server_bind_address"]
        self.assertEqual(addr, BOX_ADDR)
        # What tasks/server-bind.yml accepts on the LAN path: an IPv4 literal, not
        # 0.0.0.0, not loopback, and the mesh switch off.
        self.assertRegex(addr, r"^[0-9]+[.][0-9]+[.][0-9]+[.][0-9]+$")
        self.assertNotIn(addr, ("0.0.0.0",))
        self.assertFalse(addr.startswith("127."))
        self.assertNotIn("spire_server_bind_on_mesh", values)

    def test_without_the_leg_nothing_is_declared(self):
        for then in ("", "obs", "network-tap"):
            self.assertEqual(self.run_step(then), 'netbird_version: "0.0.0"\n', then)

    def test_it_is_declared_before_the_founder_reaches_phase_10(self):
        text = SCRIPT.read_text()
        self.assertLess(text.index("spire_server_bind_address"), text.index('step founder-to-10 "$TO10"'))


if __name__ == "__main__":
    unittest.main()
