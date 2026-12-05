#!/usr/bin/env python3
"""ops/e2e/vm/run.sh --node-address USER@ADDRESS: a type that allows it (small-computer, gate
row J12 on hardware) runs its cases on a real machine in place of the VM.

Here: the option's checks, run as run.sh runs them; vm_ssh, the type's initramfs reach and
its Tang server aimed at the real machine and at an address it can reach; no VM made."""
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUN = ROOT / "ops/e2e/vm/run.sh"
VM = ROOT / "ops/e2e/vm/vm.sh"
SC = ROOT / "ops/e2e/vm/types/small-computer.sh"


def function(src, name):
    start = src.index(f"\n{name}() {{") + 1
    return src[start:src.index("\n}\n", start) + 3]


def run(args, env=None):
    p = subprocess.run(["bash", str(RUN), *args], capture_output=True, text=True, timeout=60,
                       env={**os.environ, **(env or {})})
    return p.returncode, p.stdout + p.stderr


class RealNode(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = Path(self.tmp.name)
        self.key = d / "key"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(self.key)], check=True)
        self.known = d / "known_hosts"
        host = d / "host"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(host)], check=True)
        self.known.write_text("192.0.2.10 " + " ".join((d / "host.pub").read_text().split()[:2]) + "\n")
        self.gb = d / "goatbuilder"
        self.gb.write_text("#!/bin/sh\n"); self.gb.chmod(0o755)
        self.env = {"VM_NODE_KEY": str(self.key), "VM_NODE_KNOWN_HOSTS": str(self.known)}

    def tearDown(self):
        self.tmp.cleanup()

    def test_what_the_option_refuses_before_anything_runs(self):
        for typ, addr, env, says in (
                ("small-computer", "ubuntu@", self.env, "--node-address is <user>@<IPv4 address>"),
                ("small-computer", "ubuntu@192.0.2.10 x", self.env, "--node-address is <user>@<IPv4 address>"),
                ("small-computer", "ubuntu@192.0.2.10", {}, "needs VM_NODE_KEY"),
                ("small-computer", "ubuntu@192.0.2.10", {"VM_NODE_KEY": str(self.key)}, "needs VM_NODE_KNOWN_HOSTS"),
                ("breakglass", "ubuntu@192.0.2.10", self.env, "breakglass does not run on a real machine")):
            rc, out = run([typ, "--goatbuilder", str(self.gb), "--node-address", addr], env)
            self.assertEqual(rc, 2, (typ, addr, out))
            self.assertIn(says, out, (typ, addr))

    def test_only_a_type_that_says_so_runs_on_a_real_machine(self):
        self.assertIn("\nREAL_NODE=yes\n", SC.read_text())
        self.assertIn("grep -qx 'REAL_NODE=yes' \"$HERE/types/$TYPE.sh\"", RUN.read_text())

    def test_vm_ssh_reaches_the_real_machine_as_its_user_with_the_known_host_key(self):
        src = VM.read_text()
        p = subprocess.run(["bash", "-c", 'ssh() { printf "%%s\\n" "$@"; }\n%s\nVM_WORK=/w VM_PORT=22 VM_HOST=192.0.2.10 VM_USER=ubuntu VM_KNOWN_HOSTS=/k vm_ssh true' % function(src, "vm_ssh")],
                           capture_output=True, text=True, timeout=30)
        args = p.stdout.split()
        self.assertIn("ubuntu@192.0.2.10", args)
        self.assertIn("UserKnownHostsFile=/k", args)
        self.assertIn("StrictHostKeyChecking=yes", args)
        p = subprocess.run(["bash", "-c", 'ssh() { printf "%%s\\n" "$@"; }\n%s\nVM_WORK=/w VM_PORT=2222 vm_ssh true' % function(src, "vm_ssh")],
                           capture_output=True, text=True, timeout=30)
        args = p.stdout.split()
        self.assertIn("goatvm@127.0.0.1", args)
        self.assertIn("UserKnownHostsFile=/dev/null", args)

    def test_the_initramfs_and_tang_are_reached_where_the_machine_is(self):
        src = SC.read_text()
        self.assertIn('root@"${VM_HOST:-127.0.0.1}"', function(src, "sc_initramfs"))
        tang = function(src, "sc_tang")
        self.assertIn('TCP-LISTEN:$TANG_PORT,bind=${TANG_BIND:-127.0.0.1}', tang)
        self.assertIn('${TANG_HOST:-10.0.2.2}', tang)
        self.assertIn('TANG_URL=http://${TANG_HOST:-10.0.2.2}:$TANG_PORT', function(src, "sc_bind_tang"))

    def test_a_real_machine_needs_its_tang_address_before_anything_is_encrypted(self):
        # tang-server is the type's first case: on a real machine with no TANG_HOST or
        # TANG_BIND it stops there, before the root is touched.
        tang = function(SC.read_text(), "sc_tang")
        for env, ok in (("VM_HOST=192.0.2.10", False), ("VM_HOST=192.0.2.10 TANG_HOST=198.51.100.7", False),
                        ("VM_HOST=192.0.2.10 TANG_BIND=198.51.100.7", False)):
            p = subprocess.run(["bash", "-c", "%s\n%s sc_tang" % (tang, env)], capture_output=True, text=True, timeout=30)
            self.assertNotEqual(p.returncode, 0, (env, p.stdout))
            self.assertIn("needs TANG_HOST and TANG_BIND", p.stdout)
        self.assertLess(SC.read_text().index("step tang-server"), SC.read_text().index("step encrypt-rootfs"))

    def test_run_sh_makes_no_vm_for_a_real_machine_and_declares_it(self):
        src = RUN.read_text()
        self.assertIn('if [ -n "$NODE_ADDR" ]; then', src)
        self.assertIn("vm_real_node || exit 1", src)
        self.assertIn('ansible_user=%s', src)
        self.assertIn('VM_ACCEL=real', src)


if __name__ == "__main__":
    unittest.main()
