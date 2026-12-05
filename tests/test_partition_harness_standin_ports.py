#!/usr/bin/env python3
"""The NetBird API stand-in listens on a port the kernel never hands out.

The stand-in (ops/postgres/spock/tests/partition-harness/netbird-api-standin)
binds its port on the runner itself. A port inside the kernel's ephemeral range
(net.ipv4.ip_local_port_range, 32768-60999 on Ubuntu) can already be the local
end of any outgoing connection in the job; the bind then fails, the stand-in
exits at once, and the scenario stops with "Failed to connect to 127.0.0.1".
So its default ports sit below the range."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCENARIO = ROOT / "ops/postgres/spock/tests/partition-harness/scenarios/netbird-c5-tools-off-hub-refused.sh"
RUN_SH = ROOT / "ops/postgres/spock/tests/partition-harness/run.sh"
EPHEMERAL = range(32768, 61000)
DEFAULT = re.compile(r'\$\{(HARNESS_PORT_NBAPI_[AB]):-(\d+)\}')


class StandinPorts(unittest.TestCase):
    def test_the_standin_ports_are_outside_the_ephemeral_range(self):
        found = dict(DEFAULT.findall(SCENARIO.read_text()))
        self.assertEqual(sorted(found), ["HARNESS_PORT_NBAPI_A", "HARNESS_PORT_NBAPI_B"])
        inside = {k: v for k, v in found.items() if int(v) in EPHEMERAL}
        self.assertEqual(inside, {}, "a stand-in port the kernel can hand to an outgoing connection")

    def test_run_sh_documents_the_same_defaults(self):
        found = dict(DEFAULT.findall(SCENARIO.read_text()))
        text = RUN_SH.read_text()
        for var, port in found.items():
            self.assertIn(f"{var} ({port})", text)


if __name__ == "__main__":
    unittest.main()
