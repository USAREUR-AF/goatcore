"""SSH from the break-glass node to the site's machines over the LAN (ADR 1326, hop 8).

roles/breakglass-node/tasks/lan-ssh-known-hosts.yml writes the site machines'
host keys under their LAN addresses, and an ssh_config drop-in that checks
them strictly. The play runs against two inventory hosts that connect locally:
the node, and a machine whose host key files are generated here.

Checked:
  - the known_hosts file holds each machine's keys under `<addr>,<name>`, and
    the drop-in sends the name and the address to the LAN address with
    StrictHostKeyChecking yes, no user known_hosts and UpdateHostKeys no;
  - against a real sshd on 127.0.0.1 with the machine's key, `ssh <name>`
    with the drop-in gets past the host key to authentication; against an sshd
    with another key, it is refused with "Host key verification failed";
  - refused, naming the entry, with nothing written: an addr that is not one of
    the machine's addresses, a machine with none of the key files, an entry
    naming a host not in the inventory;
  - an empty list removes both files;
  - the role includes the tasks.

Run: python3 -m pytest tests/test_breakglass_lan_ssh_known_hosts.py
"""
import os
import pwd
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
ROLE = ROOT / "ops/ansible/roles/breakglass-node"
TASKS = ROLE / "tasks/lan-ssh-known-hosts.yml"


def require(case, tool, env):
    if shutil.which(tool):
        return
    if os.environ.get(env) == "1":
        case.fail(f"{env}=1 but {tool} is not on PATH")
    case.skipTest(f"{tool} is required")


def sshd_path():
    for p in (shutil.which("sshd"), "/usr/sbin/sshd"):
        if p and os.access(p, os.X_OK):
            return p
    return None


class LanSshKnownHosts(unittest.TestCase):
    def setUp(self):
        require(self, "ansible-playbook", "GOAT_TEST_REQUIRE_ANSIBLE")
        require(self, "ssh-keygen", "GOAT_TEST_REQUIRE_SSHD")
        if not shutil.which("ip"):
            self.skipTest("ip (iproute2) is required")
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.keys = self.tmp / "machine"
        self.keys.mkdir()
        for t in ("ed25519", "ecdsa"):
            subprocess.run(["ssh-keygen", "-q", "-t", t, "-N", "", "-f", str(self.keys / f"ssh_host_{t}_key")],
                           check=True)
        self.known = self.tmp / "known_hosts"
        self.conf = self.tmp / "lan.conf"
        (self.tmp / "inventory.ini").write_text(
            "[breakglass]\nbg-1 ansible_connection=local\n\n[site]\ncore-a ansible_connection=local\n")

    def play(self, targets, key_files=None):
        play = [{
            "hosts": "breakglass",
            "gather_facts": False,
            "vars": {
                "breakglass_lan_ssh_targets": targets,
                "breakglass_lan_ssh_host_key_files": key_files or [
                    str(self.keys / "ssh_host_ed25519_key.pub"), str(self.keys / "ssh_host_ecdsa_key.pub")],
                "breakglass_lan_ssh_known_hosts_path": str(self.known),
                "breakglass_lan_ssh_config_path": str(self.conf),
                "breakglass_lan_ssh_config_standalone": True,
                # The files' owner and group: the user running the test.
                "breakglass_lan_ssh_file_owner": pwd.getpwuid(os.getuid()).pw_name,
            },
            "tasks": [{"ansible.builtin.include_tasks": str(TASKS)}],
        }]
        p = self.tmp / "play.yml"
        p.write_text(yaml.safe_dump(play, sort_keys=False))
        env = {**os.environ, "ANSIBLE_NOCOLOR": "1", "ANSIBLE_RETRY_FILES_ENABLED": "0",
               "ANSIBLE_LOCAL_TEMP": str(self.tmp / "al"), "ANSIBLE_REMOTE_TEMP": str(self.tmp / "ar"),
               "ANSIBLE_LOCALHOST_WARNING": "false"}
        return subprocess.run(["ansible-playbook", "-i", str(self.tmp / "inventory.ini"), str(p)],
                              capture_output=True, text=True, env=env, timeout=120)

    def pub(self, t):
        return " ".join((self.keys / f"ssh_host_{t}_key.pub").read_text().split()[:2])

    def test_known_hosts_and_drop_in(self):
        r = self.play([{"host": "core-a", "addr": "127.0.0.1", "name": "core-a-lan"}])
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        lines = [l for l in self.known.read_text().splitlines() if l and not l.startswith("#")]
        self.assertEqual(lines, [f"127.0.0.1,core-a-lan {self.pub('ed25519')}",
                                 f"127.0.0.1,core-a-lan {self.pub('ecdsa')}"])
        conf = self.conf.read_text()
        for line in ("Host core-a-lan 127.0.0.1", "HostName 127.0.0.1",
                     f"GlobalKnownHostsFile {self.known}", "UserKnownHostsFile /dev/null",
                     "StrictHostKeyChecking yes", "UpdateHostKeys no"):
            self.assertIn(line, conf)

    def test_a_real_sshd_is_reached_only_with_the_declared_key(self):
        sshd = sshd_path()
        if not sshd:
            if os.environ.get("GOAT_TEST_REQUIRE_SSHD") == "1":
                self.fail("GOAT_TEST_REQUIRE_SSHD=1 but sshd is not installed")
            self.skipTest("sshd is required")
        r = self.play([{"host": "core-a", "addr": "127.0.0.1", "name": "core-a-lan"}])
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        other = self.tmp / "other"
        other.mkdir()
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(other / "key")], check=True)

        def attempt(host_key):
            with socket.socket() as s:
                s.bind(("127.0.0.1", 0))
                port = s.getsockname()[1]
            proc = subprocess.Popen([sshd, "-D", "-e", "-f", "/dev/null", "-p", str(port),
                                     "-o", "ListenAddress=127.0.0.1", "-o", f"HostKey={host_key}",
                                     "-o", f"PidFile={self.tmp / 'sshd.pid'}", "-o", "UsePAM=no"],
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            try:
                for _ in range(50):
                    try:
                        socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
                        break
                    except OSError:
                        time.sleep(0.1)
                out = subprocess.run(["ssh", "-F", str(self.conf), "-p", str(port),
                                      "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
                                      "-o", "IdentityFile=/dev/null", "-o", "ConnectTimeout=5",
                                      "core-a-lan", "true"],
                                     capture_output=True, text=True, timeout=30)
                return out.stderr
            finally:
                proc.terminate()
                proc.wait(timeout=10)

        # The file names each machine for port 22; sshd here listens on a free
        # port, which ssh looks up as [addr]:port, so the same keys are added
        # under that form.
        self.known.write_text(self.known.read_text() + "".join(
            f"[127.0.0.1]:*,core-a-lan {k}\n" for k in (self.pub("ed25519"), self.pub("ecdsa"))))
        good = attempt(self.keys / "ssh_host_ed25519_key")
        self.assertIn("Permission denied", good)
        self.assertNotIn("Host key verification failed", good)
        bad = attempt(other / "key")
        self.assertIn("Host key verification failed", bad)

    def test_an_address_not_on_the_machine_is_refused(self):
        r = self.play([{"host": "core-a", "addr": "192.0.2.77"}])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("has no IPv4 address 192.0.2.77", r.stdout)
        self.assertFalse(self.known.exists())

    def test_a_machine_with_no_host_key_is_refused(self):
        r = self.play([{"host": "core-a", "addr": "127.0.0.1"}], key_files=[str(self.tmp / "absent.pub")])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("has none of the host keys", r.stdout)
        self.assertFalse(self.known.exists())

    def test_a_host_not_in_the_inventory_is_refused(self):
        r = self.play([{"host": "core-z", "addr": "127.0.0.1"}])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("needs host (a host in this inventory)", r.stdout)

    def test_an_empty_list_removes_both_files(self):
        self.assertEqual(self.play([{"host": "core-a", "addr": "127.0.0.1"}]).returncode, 0)
        self.assertTrue(self.known.exists() and self.conf.exists())
        r = self.play([])
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertFalse(self.known.exists() or self.conf.exists())


class RoleWiring(unittest.TestCase):
    def test_the_role_includes_the_tasks_unconditionally(self):
        tasks = yaml.safe_load((ROLE / "tasks/main.yml").read_text())
        hit = [t for t in tasks if t.get("ansible.builtin.include_tasks") == "lan-ssh-known-hosts.yml"]
        self.assertEqual(len(hit), 1)
        self.assertNotIn("when", hit[0])


if __name__ == "__main__":
    unittest.main()
