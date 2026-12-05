"""A run of the spire role gives an agent a new join token when the SVID it stored can no longer be used.

The pinned SPIRE agent (1.11) keeps its SVID in `agent-data.json` and uses it
while it has not expired, never attesting again while it holds one. A join
token is single-use. So an agent whose stored SVID the server no longer
accepts recovers only if the play mints a new token, and, where the stored
SVID has not expired, moves that file aside so the agent attests with it.
That is the case for an agent:

- off for longer than its SVID's lifetime (spire_agent_svid_ttl): expired;
- evicted on the server, or one whose server's datastore was re-created: the
  server does not know the agent the SVID names (`agent show` NotFound);
- that removed its own SVID after the server refused it: no SVID in the file.

The play mints no token for a node whose agent the server has banned.

Checked here: what `files/spire-agent-svid-state.py` reads from agent-data.json
(absent, unreadable, no SVID, expired, valid), and that both places that mint
a token (tasks/main.yml for the server's own agent, tasks/agent-only.yml for an
agent-only node) decide by `tasks/agent-svid.yml`, not by the file's presence.

Run: python3 -m pytest tests/test_spire_agent_reattests_when_its_svid_is_unusable.py
"""
from pathlib import Path
import json
import subprocess
import sys
import tempfile
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
ROLE = ROOT / "ops/ansible/roles/spire"
SCRIPT = ROLE / "files/spire-agent-svid-state.py"
CHECK = "agent-svid.yml"

# Self-signed EC certificates shaped like an agent SVID (a SPIFFE ID in the URI SAN).
EXPIRED = (
    "MIIB2TCCAYCgAwIBAgIUNOl4xwd3kjigj29PFFiwyayw0yowCgYIKoZIzj0EAwIwHTELMAkGA1UEBhMCVVMxDjAMBgNVBAoMBVNQSVJFMB4XDTIw"
    "MDEwMTAwMDAwMFoXDTIwMDEwMjAwMDAwMFowHTELMAkGA1UEBhMCVVMxDjAMBgNVBAoMBVNQSVJFMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE"
    "jWIrKR/4/SpVajK/HZ4K+/hojraDZ6UaR8HukjGEwMCtt62N8rn01J6OK5rOhioFqb/ilJdzQpmQZSAGBm3DZKOBnTCBmjAdBgNVHQ4EFgQUkuZg"
    "1IQn8NVKPXFyMsEelRUfzKAwHwYDVR0jBBgwFoAUkuZg1IQn8NVKPXFyMsEelRUfzKAwDwYDVR0TAQH/BAUwAwEB/zBHBgNVHREEQDA+hjxzcGlm"
    "ZmU6Ly96YWdyb3MudGVzdC9zcGlyZS9hZ2VudC9qb2luX3Rva2VuLzBiN2U1YzJhLWV4cGlyZWQwCgYIKoZIzj0EAwIDRwAwRAIgfAxFUcrgEr4x"
    "g3QiDCqkAYlHrUJ/WEKnpMo4ArffwMICIFak6uJorNmK8+BqbXOkrsz9zDYxcdhI8GtrQYxbnmZ3"
)
VALID = (  # valid until 2125
    "MIIB2jCCAYCgAwIBAgIUKqfE9/MLcnzN3KA27qMrnORbIQMwCgYIKoZIzj0EAwIwHTELMAkGA1UEBhMCVVMxDjAMBgNVBAoMBVNQSVJFMCAXDTI2"
    "MDEwMTAwMDAwMFoYDzIxMjUwMTAxMDAwMDAwWjAdMQswCQYDVQQGEwJVUzEOMAwGA1UECgwFU1BJUkUwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNC"
    "AATu5tl244aNp1A3zaMaAIyWtvqSVPbgPCWRNlNaa59tCaxfn9Dtsh0E/THvTAdXs4i69bTpGieotiHxuY/J8qaPo4GbMIGYMB0GA1UdDgQWBBQ3"
    "1Cp71959+MYG7CnnS2CKQNFEnjAfBgNVHSMEGDAWgBQ31Cp71959+MYG7CnnS2CKQNFEnjAPBgNVHRMBAf8EBTADAQH/MEUGA1UdEQQ+MDyGOnNw"
    "aWZmZTovL3phZ3Jvcy50ZXN0L3NwaXJlL2FnZW50L2pvaW5fdG9rZW4vMGI3ZTVjMmEtdmFsaWQwCgYIKoZIzj0EAwIDSAAwRQIgHsD8wKxq5G5m"
    "CBQ+zKs37bTqXyGspqQBW0dSCA37qOYCIQCDSZX8H+tB1lraa4ejxbBav4c/gZCkTBy4Ooo02/RBRg=="
)


def tasks(node):
    """(task, the block it is in or None) for every task in a task list."""
    if isinstance(node, list):
        for t in node:
            yield from tasks(t)
    elif isinstance(node, dict):
        if any(k in node for k in ("block", "rescue", "always")):
            for key in ("block", "rescue", "always"):
                for t, _ in tasks(node.get(key)):
                    yield t, node
        else:
            yield node, None


def load(name):
    return yaml.safe_load((ROLE / "tasks" / name).read_text())


def whens(task, block):
    out = []
    for n in (task, block or {}):
        w = n.get("when")
        out += w if isinstance(w, list) else ([w] if w is not None else [])
    return [str(w) for w in out]


class SvidState(unittest.TestCase):
    def state(self, content):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "agent-data.json"
            if content is not None:
                p.write_text(content)
            r = subprocess.run([sys.executable, str(SCRIPT), str(p)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.loads(r.stdout)

    def test_no_file_is_absent(self):
        self.assertEqual(self.state(None)["state"], "absent")

    def test_a_file_that_is_not_json_is_unreadable(self):
        self.assertEqual(self.state("{not json")["state"], "unreadable")

    def test_a_file_without_an_svid_has_none(self):
        self.assertEqual(self.state(json.dumps({"svid": None, "bundle": [VALID], "reattestable": False}))["state"], "no-svid")

    def test_an_expired_svid_is_expired(self):
        s = self.state(json.dumps({"svid": [EXPIRED], "bundle": [EXPIRED], "reattestable": False}))
        self.assertEqual(s["state"], "expired")
        self.assertEqual(s["spiffe_id"], "spiffe://zagros.test/spire/agent/join_token/0b7e5c2a-expired")

    def test_a_valid_svid_names_its_agent(self):
        s = self.state(json.dumps({"svid": [VALID], "bundle": [VALID], "reattestable": False}))
        self.assertEqual(s["state"], "valid")
        self.assertEqual(s["spiffe_id"], "spiffe://zagros.test/spire/agent/join_token/0b7e5c2a-valid")


class BothPathsDecideByTheCheck(unittest.TestCase):
    def test_each_token_mint_follows_the_check_and_needs_an_unusable_svid(self):
        for f in ("main.yml", "agent-only.yml"):
            seen_check, mints = False, 0
            for t, block in tasks(load(f)):
                inc = t.get("ansible.builtin.include_tasks") or t.get("ansible.builtin.import_tasks")
                if inc == CHECK:
                    seen_check = True
                cmd = (t.get("ansible.builtin.command") or {})
                cmd = cmd.get("cmd", "") if isinstance(cmd, dict) else str(cmd)
                if "token generate" in cmd:
                    mints += 1
                    self.assertTrue(seen_check, f"{f}: '{t.get('name')}' mints a token before {CHECK} runs")
                    self.assertIn("not spire_agent_svid_usable", whens(t, block), f"{f}: '{t.get('name')}'")
            self.assertEqual(mints, 1, f)

    def test_no_task_judges_the_agent_by_the_files_presence(self):
        for f in sorted((ROLE / "tasks").glob("*.yml")):
            for t, _ in tasks(yaml.safe_load(f.read_text())):
                st = t.get("ansible.builtin.stat") or t.get("stat")
                if isinstance(st, dict):
                    self.assertNotIn("/agent/", str(st.get("path")), f"{f.name}: '{t.get('name')}'")

    def test_the_check_moves_an_unusable_svid_aside_only_after_stopping_the_agent(self):
        stop = move = None
        for i, (t, block) in enumerate(tasks(load(CHECK))):
            cmd = t.get("ansible.builtin.command") or {}
            cmd = cmd.get("cmd", "") if isinstance(cmd, dict) else str(cmd)
            if "docker stop spire-agent" in cmd:
                stop = i
            if cmd.startswith("mv ") and "agent-data.json" in cmd:
                move = i
                self.assertIn("not spire_agent_svid_usable", whens(t, block))
        self.assertIsNotNone(move, "no task moves agent-data.json aside")
        self.assertIsNotNone(stop, "no task stops the agent")
        self.assertLess(stop, move)

    def test_the_check_refuses_a_banned_node(self):
        fails = [t for t, _ in tasks(load(CHECK)) if "ansible.builtin.fail" in t]
        self.assertTrue(any("banned" in str(t["ansible.builtin.fail"].get("msg", "")) for t in fails), fails)

    def test_an_agent_only_node_waits_for_a_valid_svid(self):
        waits = [t for t, _ in tasks(load("agent-only.yml"))
                 if "spire-agent-svid-state.py" in str(t.get("ansible.builtin.script", "")) and "until" in t]
        self.assertEqual(len(waits), 1, waits)
        self.assertIn("valid", str(waits[0]["until"]))


if __name__ == "__main__":
    unittest.main()
