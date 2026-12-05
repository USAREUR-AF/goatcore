#!/usr/bin/env python3
"""ops/e2e/vm/types/goatrope.sh: the goatrope type at the VM tier, without a VM.

The scenario's declaration is what goatrope's own play takes (a listen tap on a mirror
port, and decode-and-send as goatrope_extra_toml); each refusal it asks join-node for
breaks exactly one of the goatrope owner's rules; its pin is the public fleet-pins row;
vm-types runs it on amd64 and arm64; and ops/e2e/vm/udp-feed.py, which judges
decode-and-send, counts at the send's destination only what the machine forwarded."""
import importlib.util
import os
import re
import shutil
import socket
import subprocess
import threading
import tomllib
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
TYPES = ROOT / "ops/e2e/vm/types"
TYPE = TYPES / "goatrope.sh"
FEED = ROOT / "ops/e2e/vm/udp-feed.py"
WORKFLOW = ROOT / ".github/workflows/vm-types.yml"

# The variables a test reads, as the scenario sets them once run.sh sources it.
NAMES = ["GOATROPE_PIN", "GOATROPE_ARCHIVE", "SEND_PORT", "SEND_SINK", "HOST_VARS",
         "GR_NO_ROLE", "GR_EXTRA_TAP", "GR_EXTRA_RELAY", "GR_BAD_TOML", "PUBLIC", "OPT_IN"]


def scenario():
    """The scenario's variables, sourced as run.sh sources it (HERE is ops/e2e/vm)."""
    script = 'HERE="$1"; VM_ARCH=amd64; source "$2"; for n in %s; do printf "%%s\\0%%s\\0" "$n" "${!n}"; done' % " ".join(NAMES)
    out = subprocess.run(["bash", "-c", script, "-", str(ROOT / "ops/e2e/vm"), str(TYPE)],
                         capture_output=True, text=True, check=True).stdout
    parts = out.split("\0")
    return dict(zip(parts[0::2], parts[1::2]))


def extra(host_vars):
    return yaml.safe_load(host_vars)["goatrope_extra_toml"]


def load_feed():
    spec = importlib.util.spec_from_file_location("udp_feed", FEED)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


class Scenario(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.v = scenario()
        cls.src = TYPE.read_text()

    def test_the_script_parses_and_is_shellcheck_clean(self):
        self.assertEqual(subprocess.run(["bash", "-n", str(TYPE)]).returncode, 0)
        if shutil.which("shellcheck") is None:
            self.fail("shellcheck is not installed: install it (apt-get install shellcheck)")
        r = subprocess.run(["shellcheck", "-x", "-s", "bash", str(TYPE)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_the_pin_is_the_public_fleet_pins_row(self):
        row = yaml.safe_load((ROOT / "ops/pins/fleet-pins.yaml").read_text())["components"]["goatrope"]
        self.assertEqual(self.v["GOATROPE_PIN"], row["fleet"])
        self.assertIn(self.v["GOATROPE_ARCHIVE"], row["release"]["files"].values())
        # The row itself, kept as it is, in a goatnet that opts in to it.
        self.assertIn("goatrope", self.v["PUBLIC"].split())
        self.assertIn("goatrope", self.v["OPT_IN"].split())

    def test_the_declaration_is_a_listen_tap_on_a_mirror_port_with_one_send(self):
        hv = yaml.safe_load(self.v["HOST_VARS"])
        # goatrope's role takes exactly these tap keys, and records what it taps.
        self.assertEqual(set(hv["tap"]), {"mode", "source", "ports", "management"})
        self.assertEqual(hv["tap"], {"mode": "listen", "source": "mirror-port", "ports": ["tap0"], "management": "mgmt0"})
        self.assertEqual(hv["goatrope_record"]["ports"], ["tap0"])
        doc = tomllib.loads(hv["goatrope_extra_toml"])
        self.assertEqual(set(doc), {"send"})
        (send,) = doc["send"]
        self.assertEqual(send["port"], "tap0")
        self.assertEqual(send["match"], {"protocol": "udp", "dst_port": int(self.v["SEND_PORT"])})
        # The runner, over the management interface (QEMU user networking's host address).
        self.assertEqual(send["to"], ["udp://10.0.2.2:%s" % self.v["SEND_SINK"]])

    def test_each_refusal_breaks_one_rule_and_nothing_else(self):
        good = yaml.safe_load(self.v["HOST_VARS"])
        for name in ("GR_NO_ROLE", "GR_EXTRA_TAP", "GR_EXTRA_RELAY", "GR_BAD_TOML"):
            hv = yaml.safe_load(self.v[name])
            self.assertEqual({k: v for k, v in hv.items() if k != "goatrope_extra_toml"},
                             {k: v for k, v in good.items() if k != "goatrope_extra_toml"}, name)
        self.assertNotIn("send", tomllib.loads(extra(self.v["GR_NO_ROLE"])))
        self.assertNotIn("decode", tomllib.loads(extra(self.v["GR_NO_ROLE"])))
        self.assertIn("tap", tomllib.loads(extra(self.v["GR_EXTRA_TAP"])))
        self.assertIn("relay", tomllib.loads(extra(self.v["GR_EXTRA_RELAY"])))
        for name in ("GR_EXTRA_TAP", "GR_EXTRA_RELAY"):
            self.assertIn("send", tomllib.loads(extra(self.v[name])), name)
        with self.assertRaises(tomllib.TOMLDecodeError):
            tomllib.loads(extra(self.v["GR_BAD_TOML"]))

    def test_the_owners_rows_in_order(self):
        steps = re.findall(r"^\s*step ([a-z0-9-]+) ", self.src, re.M)
        want = ["refused-no-role", "refused-tap-table", "refused-relay", "refused-bad-toml",
                "declared-listen", "phase-13", "goatrope-installed", "goatrope-check",
                "send-reaches-destination", "listen-sends-nothing", "doctor-live",
                "phase-13-again", "goatrope-left-alone"]
        self.assertEqual([s for s in steps if s in want], want)
        # Every refusal comes from a dry run, before any phase.
        for s in want[:4]:
            line = next(l for l in self.src.splitlines() if re.match(r"\s*step %s " % s, l))
            self.assertIn('"!Phase 1 ·"', line, s)
            self.assertIn('--dry-run', line, s)

    def test_vm_types_runs_every_type_file_and_goatrope_on_both_arches(self):
        wf = yaml.safe_load(WORKFLOW.read_text())
        amd64 = wf["jobs"]["amd64"]["strategy"]["matrix"]["type"]
        for f in TYPES.glob("*.sh"):
            self.assertIn(f.stem, amd64, f.name)
        arm64 = wf["jobs"]["arm64"]
        self.assertIn("goatrope", arm64["strategy"]["matrix"]["type"])
        self.assertIn("network-tap", arm64["strategy"]["matrix"]["type"])
        run = " ".join(s.get("run", "") for s in arm64["steps"])
        self.assertIn('run.sh "${{ matrix.type }}" --arch arm64', run)
        # PyYAML reads the key `on` as True.
        self.assertIn("ops/e2e/vm/**", wf[True]["pull_request"]["paths"])

    def test_vm_types_runs_these_tests(self):
        run = " ".join(s.get("run", "") for j in yaml.safe_load(WORKFLOW.read_text())["jobs"].values() for s in j["steps"])
        self.assertIn("tests/test_vm_type_goatrope.py", run)


class UdpFeed(unittest.TestCase):
    """udp-feed.py sends numbered UDP datagrams onto a hub's end and counts them at the
    send's destination. Here a stand-in for goatrope reads the hub's end as the machine's
    tap port would and forwards each matching payload, as a [[send]] does."""

    def setUp(self):
        self.feed = load_feed()

    def free_base(self):
        for base in range(42000, 60000, 100):
            try:
                ss = [socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(3)]
                for s, p in zip(ss, (base + 10, base + 11, base + 90)):
                    s.bind(("127.0.0.1", p))
                for s in ss:
                    s.close()
                return base
            except OSError:
                for s in ss:
                    s.close()
        self.fail("no free port base")

    def run_feed(self, forward, count=50, expect=None):
        base = self.free_base()
        hub = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)  # QEMU's port for end 1a
        hub.bind(("127.0.0.1", base + 10))
        hub.settimeout(0.2)
        sink = base + 90
        stop = threading.Event()

        def machine():
            out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            while not stop.is_set():
                try:
                    f = hub.recv(65535)
                except socket.timeout:
                    continue
                payload = forward(f)
                if payload is not None:
                    out.sendto(payload, ("127.0.0.1", sink))
            out.close()

        t = threading.Thread(target=machine)
        t.start()
        try:
            args = [str(base), "--from", "1a", "--port", "40200", "--sink", str(sink), "--count", str(count), "--wait", "1"]
            if expect is not None:
                args += ["--expect", str(expect)]
            return subprocess.run(["python3", str(FEED)] + args, capture_output=True, text=True, timeout=60)
        finally:
            stop.set()
            t.join()
            hub.close()

    @staticmethod
    def udp_payload(f, port=40200):
        """What a [[send]] matching udp dst_port 40200 forwards: the datagram's payload."""
        if f[12:14] != b"\x08\x00" or f[23] != 17:
            return None
        ihl = (f[14] & 0x0F) * 4
        u = 14 + ihl
        if int.from_bytes(f[u + 2:u + 4], "big") != port:
            return None
        return f[u + 8:u + int.from_bytes(f[u + 4:u + 6], "big")]

    def test_every_datagram_forwarded_is_counted(self):
        r = self.run_feed(self.udp_payload)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("received 50 of them at the send's destination", r.stdout)
        self.assertRegex(r.stdout, r"run [0-9a-f]{16}: 50 UDP datagrams to 198\.51\.100\.2:40200 from end 1a")

    def test_a_machine_that_forwards_nothing_fails(self):
        r = self.run_feed(lambda f: None)
        self.assertEqual(r.returncode, 1)
        self.assertIn("received 0 of them", r.stdout)

    def test_a_machine_that_drops_some_fails(self):
        n = [0]

        def every_other(f):
            n[0] += 1
            return self.udp_payload(f) if n[0] % 2 else None
        r = self.run_feed(every_other)
        self.assertEqual(r.returncode, 1)
        self.assertIn("received 25 of them", r.stdout)

    def test_the_whole_frame_or_another_run_is_not_counted(self):
        r = self.run_feed(lambda f: f)
        self.assertEqual(r.returncode, 1)
        self.assertIn("received 0 of them", r.stdout)


if __name__ == "__main__":
    unittest.main()
