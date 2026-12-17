#!/usr/bin/env python3
"""ops/e2e/vm/udp-feed.py, without a VM: it counts at a [[send]]'s destination only the
datagrams of its own run that the machine forwarded (ops/e2e/vm/types/goatrope.sh)."""
import socket
import subprocess
import threading
import unittest
from pathlib import Path

FEED = Path(__file__).resolve().parents[1] / "ops/e2e/vm/udp-feed.py"


class UdpFeed(unittest.TestCase):
    """udp-feed.py sends numbered UDP datagrams onto a hub's end and counts them at the
    send's destination. Here a stand-in for goatrope reads the hub's end as the machine's
    tap port would and forwards each matching payload, as a [[send]] does."""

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
