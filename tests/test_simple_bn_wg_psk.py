#!/usr/bin/env python3
"""simple-bn stage 1: the WireGuard peer's optional preshared key (simple_bn.wireguard.peer.psk_env).

1. ops/ansible/simple-bn-wg-prepare.yml's peer tasks, run by ansible-playbook -v on localhost with
   their /etc/goat-peering-wg paths moved into a temporary directory: with psk_env the key is
   written only to <interface>.psk, mode 600, and the link environment names that file; without
   it no key file remains; a malformed key is refused by its variable's name. The key never
   appears in the run's output.
2. goat-peering-wg's link script, run with stand-ins for wg, ip and nft: the key is piped to
   `wg set ... preshared-key /dev/stdin`, never put on a command line; with no key file the
   peer's preshared key is set to none (/dev/null).

Run: python3 -m pytest tests/test_simple_bn_wg_psk.py
"""
import os
import shutil
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
PLAY = ROOT / "ops/ansible/simple-bn-wg-prepare.yml"
LINK = ROOT / "ops/ansible/roles/goat-peering-wg/templates/goat-peering-wg-link.sh.j2"

PEER_PUB = "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg="   # a valid-shaped public key, not a real one
PSK = "bW9ja3ByZXNoYXJlZGtleTAxMjM0NTY3ODkwMTIzNDU="       # 44 characters, 32 bytes
IFACE = "sbn-lab"


def peer_tasks(confdir):
    play = yaml.safe_load(PLAY.read_text())[0]
    block = next(t for t in play["tasks"] if "block" in t)
    tasks = []
    for t in block["block"]:
        if "ansible.builtin.systemd" in t:
            continue
        text = yaml.safe_dump(t).replace("/etc/goat-peering-wg/", confdir + "/")
        t = yaml.safe_load(text)
        for mod in ("ansible.builtin.copy", "ansible.builtin.file"):
            for k in ("owner", "group"):
                t.get(mod, {}).pop(k, None)
        tasks.append(t)
    return tasks


@unittest.skipUnless(shutil.which("ansible-playbook"), "needs ansible-playbook (CI installs ansible-core)")
class PreparePlay(unittest.TestCase):
    def run_play(self, confdir, peer, env):
        decl = {"interface": IFACE, "listen_port": 51821, "peer": peer}
        play = [{"hosts": "localhost", "gather_facts": False,
                 "vars": {"simple_bn": {"wireguard": decl, "receiver": {"label": "lab"}}},
                 "tasks": peer_tasks(confdir)}]
        p = os.path.join(confdir, "..", "play.yml")
        with open(p, "w") as f:
            yaml.safe_dump(play, f)
        e = dict(os.environ, ANSIBLE_LOCALHOST_WARNING="false", ANSIBLE_INVENTORY_UNPARSED_WARNING="false",
                 ANSIBLE_NOCOLOR="1", **env)
        return subprocess.run(["ansible-playbook", "-v", "-i", "localhost,", "-c", "local", p],
                              capture_output=True, text=True, env=e, timeout=120)

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.confdir = os.path.join(self.tmp.name, "goat-peering-wg")
        os.mkdir(self.confdir)
        self.peer = {"public_key_env": "SBN_WG_PEER", "address": "198.51.100.2/30", "peer_address": "198.51.100.1"}
        self.psk_file = os.path.join(self.confdir, IFACE + ".psk")
        self.env_file = os.path.join(self.confdir, IFACE + ".env")

    def tearDown(self):
        self.tmp.cleanup()

    def test_with_a_key(self):
        r = self.run_play(self.confdir, dict(self.peer, psk_env="SBN_WG_PSK"), {"SBN_WG_PEER": PEER_PUB, "SBN_WG_PSK": PSK})
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        with open(self.psk_file) as f:
            self.assertEqual(f.read(), PSK + "\n")
        self.assertEqual(stat.S_IMODE(os.stat(self.psk_file).st_mode), 0o600)
        with open(self.env_file) as f:
            env = f.read()
        self.assertIn("WG_PEER_PSK_FILE=" + self.psk_file + "\n", env)
        self.assertNotIn(PSK, env)
        self.assertNotIn("\n\n", env)
        self.assertNotIn(PSK, r.stdout + r.stderr)

    def test_without_a_key_none_remains(self):
        with open(self.psk_file, "w") as f:
            f.write(PSK + "\n")
        r = self.run_play(self.confdir, self.peer, {"SBN_WG_PEER": PEER_PUB})
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertFalse(os.path.exists(self.psk_file))
        with open(self.env_file) as f:
            env = f.read()
        self.assertNotIn("WG_PEER_PSK_FILE", env)
        self.assertTrue(env.endswith("WG_PEER_ALLOWED=198.51.100.1/32\n"), env)

    def test_a_malformed_key_is_refused_by_name(self):
        bad = "not-a-wireguard-key-0123456789"
        r = self.run_play(self.confdir, dict(self.peer, psk_env="SBN_WG_PSK"), {"SBN_WG_PEER": PEER_PUB, "SBN_WG_PSK": bad})
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("simple_bn.wireguard.peer.psk_env names SBN_WG_PSK", r.stdout)
        self.assertNotIn(bad, r.stdout + r.stderr)
        self.assertFalse(os.path.exists(self.psk_file))


class LinkScript(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = self.tmp.name
        self.bin = os.path.join(d, "bin")
        os.mkdir(self.bin)
        self.log = os.path.join(d, "calls.log")
        # wg records its arguments and, for a key read from /dev/stdin, what it was piped
        fake_wg = f"""#!/bin/sh
printf 'wg %s\\n' "$*" >> {self.log}
case "$*" in *"/dev/stdin"*) printf 'stdin %s\\n' "$(cat)" >> {self.log} ;; esac
case "$1" in show) exit 0 ;; esac
"""
        for name, body in (("wg", fake_wg), ("ip", f"#!/bin/sh\nprintf 'ip %s\\n' \"$*\" >> {self.log}\n"),
                           ("nft", "#!/bin/sh\nexit 0\n")):
            p = os.path.join(self.bin, name)
            with open(p, "w") as f:
                f.write(body)
            os.chmod(p, 0o755)
        self.key = os.path.join(d, "if.key")
        with open(self.key, "w") as f:
            f.write("private\n")
        self.psk = os.path.join(d, "if.psk")
        with open(self.psk, "w") as f:
            f.write(PSK + "\n")
        self.script = os.path.join(d, "link.sh")
        text = LINK.read_text().replace("{{ ansible_managed }}", "test").replace("{{ peering_wg_config_dir }}", d)
        self.assertNotIn("{{", text)
        with open(self.script, "w") as f:
            f.write(text)

    def tearDown(self):
        self.tmp.cleanup()

    def run_link(self, **extra):
        env = {"PATH": self.bin + ":/usr/bin:/bin", "WG_IFNAME": IFACE, "WG_KEY_FILE": self.key,
               "WG_LISTEN_PORT": "51821", "WG_PEER_KEY": PEER_PUB, "WG_PEER_ALLOWED": "198.51.100.1/32"}
        env.update(extra)
        r = subprocess.run(["sh", self.script, "up"], capture_output=True, text=True, env=env, timeout=30)
        with open(self.log) as f:
            return r, f.read()

    def test_the_key_is_piped_never_an_argument(self):
        r, calls = self.run_link(WG_PEER_PSK_FILE=self.psk)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"wg set {IFACE} peer {PEER_PUB} preshared-key /dev/stdin\nstdin {PSK}\n", calls)
        self.assertNotIn(PSK, "\n".join(l for l in calls.splitlines() if not l.startswith("stdin ")))

    def test_no_key_file_sets_none(self):
        r, calls = self.run_link()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"wg set {IFACE} peer {PEER_PUB} preshared-key /dev/null\n", calls)

    def test_an_unreadable_key_file_stops_the_link(self):
        r, calls = self.run_link(WG_PEER_PSK_FILE=os.path.join(self.tmp.name, "missing.psk"))
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("is not readable", r.stderr)
        self.assertNotIn("preshared-key", calls)


if __name__ == "__main__":
    unittest.main()
