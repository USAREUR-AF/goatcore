#!/usr/bin/env python3
"""The slot-fragment reload watcher's signal path (zenohd-acl-reload-sighup.patch).

A router whose image carries org.goat.zenohd.acl-reload=sighup and whose
container names GOAT_ZENOH_ACL_RELOAD_FILE is sent SIGHUP instead of being
recreated. The load is recorded only when the router logs that it reloaded;
a refusal or silence falls back to the recreate. A router without the label or
the variable, or --reload recreate, is recreated as before, and is never sent
SIGHUP (its default action would end the process). A fake `docker` on PATH
stands in for the router."""
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WATCHER = ROOT / "ops/ansible/roles/goat-zenoh/files/slot-fragment-reload.py"
HEAD = "      // slot fragment sha256:"
A = ["0" * 32, "1" * 32]

FAKE_DOCKER = r'''#!/usr/bin/env python3
import json, os, sys, time
state_path = os.environ["FAKE_DOCKER_STATE"]
st = json.load(open(state_path))
args = sys.argv[1:]
st.setdefault("calls", []).append(args)
out, rc = "", 0
if args[0] == "inspect":
    fmt = args[2]
    if "Labels" in fmt:
        env = "".join(e + "\n" for e in st["env"])
        out = st["label"] + "|" + env
    else:
        out = f'{st["id"]} {st["started"]} true\n'
elif args[0] == "kill":
    st["hups"] = st.get("hups", 0) + 1
    st["log"].append([time.time(), st["hup_reply"]])
elif args[0] == "logs":
    since = float(args[2])
    out = "".join(line + "\n" for t, line in st["log"] if t >= since and line)
elif args[0] == "recreate":
    st["id"] = st["id"] + "x"
    st["started"] = str(time.time())
    st["recreates"] = st.get("recreates", 0) + 1
json.dump(st, open(state_path, "w"))
sys.stdout.write(out)
sys.exit(rc)
'''


def fragment(cns):
    body = "".join(
        f'      {{\n        id: "slot-{a}",\n        cert_common_names: ["{cn}"],\n      }},\n'
        for a, cn in zip(A, cns))
    return f"{HEAD}{hashlib.sha256(body.encode()).hexdigest()}\n{body}"


def config(cns):
    return ("access_control: {\n  subjects: [\n      // BEGIN: slot subjects\n" + fragment(cns)
            + "      // END: slot subjects\n  ],\n}\n")


class SignalReload(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        bindir = self.tmp / "bin"
        bindir.mkdir()
        (bindir / "docker").write_text(FAKE_DOCKER)
        (bindir / "docker").chmod(0o755)
        self.state = self.tmp / "state.json"
        self.cfg = self.tmp / "config.json5"
        self.loaded = self.tmp / "slot-fragment.loaded.json5"
        self.env = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}", FAKE_DOCKER_STATE=str(self.state))
        self.router(label="sighup", env=["GOAT_ZENOH_ACL_RELOAD_FILE=/etc/zenoh/host/config.json5"],
                    reply="SIGHUP: access_control reloaded from /etc/zenoh/host/config.json5")
        # The router has loaded A0's first CN; the portal has since revoked it.
        self.loaded.write_text(fragment([f"{A[0]}.g1", f"{A[1]}.unassigned"]))
        old = time.time() - 60
        os.utime(self.loaded, (old, old))
        self.cfg.write_text(config([f"{A[0]}.unassigned", f"{A[1]}.unassigned"]))

    def router(self, label, env, reply):
        self.state.write_text(json.dumps(
            {"label": label, "env": env, "hup_reply": reply, "log": [], "id": "c1", "started": "t0"}))

    def st(self):
        return json.loads(self.state.read_text())

    def run_watcher(self, *extra):
        return subprocess.run(
            [sys.executable, str(WATCHER), "--config", str(self.cfg), "--container", "r",
             "--restart", "docker recreate", "--settle", "1", "--min-gap", "15", "--interval", "300", *extra],
            env=self.env, capture_output=True, text=True)

    def is_loaded(self):
        return self.loaded.read_text() == fragment([f"{A[0]}.unassigned", f"{A[1]}.unassigned"])

    def test_a_labelled_router_is_signalled_not_recreated(self):
        r = self.run_watcher()
        self.assertEqual(r.returncode, 0, r.stderr)
        st = self.st()
        self.assertEqual(st.get("hups"), 1)
        self.assertNotIn("recreates", st)
        self.assertTrue(self.is_loaded())
        self.assertFalse((self.tmp / "slot-fragment.reloads").exists(), "a signal is not a recreate")

    def test_an_addition_loads_after_min_gap_not_the_batch_interval(self):
        self.loaded.write_text(fragment([f"{A[0]}.unassigned", f"{A[1]}.unassigned"]))
        old = time.time() - 60
        os.utime(self.loaded, (old, old))
        self.cfg.write_text(config([f"{A[0]}.g1", f"{A[1]}.unassigned"]))
        r = self.run_watcher()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.st().get("hups"), 1)

    def test_a_refusal_falls_back_to_a_recreate(self):
        self.router(label="sighup", env=["GOAT_ZENOH_ACL_RELOAD_FILE=/etc/zenoh/host/config.json5"],
                    reply="SIGHUP: access_control from /etc/zenoh/host/config.json5 refused, unchanged: bad")
        r = self.run_watcher()
        self.assertEqual(r.returncode, 0, r.stderr)
        st = self.st()
        self.assertEqual((st.get("hups"), st.get("recreates")), (1, 1))
        self.assertIn("recreating instead", r.stderr)
        self.assertTrue(self.is_loaded())

    def test_silence_falls_back_to_a_recreate(self):
        self.router(label="sighup", env=["GOAT_ZENOH_ACL_RELOAD_FILE=/etc/zenoh/host/config.json5"], reply="")
        r = self.run_watcher()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.st().get("recreates"), 1)
        self.assertIn("no SIGHUP verdict", r.stderr)

    def test_an_unconfirmed_signal_falls_back_under_the_batching_rules(self):
        # An addition only, last load 60 s ago, interval 300 s: the fallback recreate
        # waits for the interval exactly as it would on an unlabelled image.
        self.router(label="sighup", env=["GOAT_ZENOH_ACL_RELOAD_FILE=/etc/zenoh/host/config.json5"], reply="")
        self.loaded.write_text(fragment([f"{A[0]}.unassigned", f"{A[1]}.unassigned"]))
        old = time.time() - 60
        os.utime(self.loaded, (old, old))
        self.cfg.write_text(config([f"{A[0]}.g1", f"{A[1]}.unassigned"]))
        r = self.run_watcher()
        self.assertEqual(r.returncode, 0, r.stderr)
        st = self.st()
        self.assertEqual(st.get("hups"), 1)
        self.assertNotIn("recreates", st)
        self.assertIn("(batched)", r.stdout)

    def test_an_unconfirmed_signal_respects_the_prompt_burst(self):
        # A revocation with the burst already spent waits for the interval too.
        self.router(label="sighup", env=["GOAT_ZENOH_ACL_RELOAD_FILE=/etc/zenoh/host/config.json5"], reply="")
        now = time.time()
        (self.tmp / "slot-fragment.reloads").write_text(" ".join(str(now - 200 + i) for i in range(4)) + "\n")
        r = self.run_watcher("--prompt-burst", "4")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("recreates", self.st())
        self.assertIn("(revocation, throttled)", r.stdout)

    def test_an_unlabelled_router_is_never_signalled(self):
        self.router(label="", env=["GOAT_ZENOH_ACL_RELOAD_FILE=/etc/zenoh/host/config.json5"], reply="")
        r = self.run_watcher()
        self.assertEqual(r.returncode, 0, r.stderr)
        st = self.st()
        self.assertNotIn("hups", st)
        self.assertEqual(st.get("recreates"), 1)

    def test_a_router_without_the_reload_file_is_never_signalled(self):
        # It would re-read its own config bind mount, which the portal's rename leaves stale.
        self.router(label="sighup", env=["RUST_LOG=info"], reply="SIGHUP: access_control reloaded from x")
        r = self.run_watcher()
        self.assertEqual(r.returncode, 0, r.stderr)
        st = self.st()
        self.assertNotIn("hups", st)
        self.assertEqual(st.get("recreates"), 1)

    def test_reload_recreate_forces_the_recreate(self):
        r = self.run_watcher("--reload", "recreate")
        self.assertEqual(r.returncode, 0, r.stderr)
        st = self.st()
        self.assertNotIn("hups", st)
        self.assertEqual(st.get("recreates"), 1)

    def test_within_min_gap_a_signal_waits(self):
        os.utime(self.loaded, None)
        r = self.run_watcher()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("(signal)", r.stdout)
        self.assertNotIn("hups", self.st())


if __name__ == "__main__":
    unittest.main()
