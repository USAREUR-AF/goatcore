"""The co-located spire-agent reaches spire-server without a DNS question.

Dialled by the name "spire-server", the agent's gRPC resolver asks for the SRV
record _grpclb._tcp.spire-server, which Docker's DNS forwards to the host's
upstream resolver. The agent runs in the server's network namespace and dials
127.0.0.1 instead, and Compose restarts it with the server.
"""

import pathlib
import re
import unittest

import jinja2
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
TEMPLATES = ROOT / "ops/ansible/roles/spire/templates"
COMPOSE = ROOT / "ops/compose/mgmt-host/docker-compose.spire.yml"

VARS = {
    "ansible_managed": "managed",
    "spire_log_level": "INFO",
    "spire_trust_domain": "zagros.example.org",
    "spire_agent_server_address": "192.0.2.10",
    "spire_agent_server_port": "8081",
    "spire_agent_trust_bundle_path": "/opt/spire/config/bundle.pem",
}


def render(agent_only):
    env = jinja2.Environment(loader=jinja2.FileSystemLoader(str(TEMPLATES)),
                             undefined=jinja2.StrictUndefined)
    env.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).lower() in ("true", "yes", "1")
    return env.get_template("agent.conf.j2").render(dict(VARS, spire_agent_only=agent_only))


def setting(conf, key):
    return re.findall(rf'^\s*{key}\s*=\s*"([^"]*)"', conf, re.MULTILINE)


class AgentConf(unittest.TestCase):
    def test_colocated_agent_dials_loopback(self):
        conf = render(False)
        self.assertEqual(setting(conf, "server_address"), ["127.0.0.1"])
        self.assertEqual(setting(conf, "server_port"), ["8081"])

    def test_agent_only_host_keeps_its_configured_address(self):
        conf = render(True)
        self.assertEqual(setting(conf, "server_address"), ["192.0.2.10"])


class ComposeShape(unittest.TestCase):
    def setUp(self):
        self.agent = yaml.safe_load(COMPOSE.read_text())["services"]["spire-agent"]

    def test_agent_shares_the_server_network_namespace(self):
        self.assertEqual(self.agent.get("network_mode"), "service:spire-server")
        self.assertNotIn("networks", self.agent)

    def test_compose_restarts_the_agent_with_the_server(self):
        dep = self.agent["depends_on"]["spire-server"]
        self.assertEqual(dep.get("condition"), "service_healthy")
        self.assertIs(dep.get("restart"), True)

    def test_agent_has_a_healthcheck(self):
        test = self.agent["healthcheck"]["test"]
        self.assertEqual(test[:3], ["CMD", "/opt/spire/bin/spire-agent", "healthcheck"])
        self.assertIn("/run/spire/sockets/agent.sock", test)


if __name__ == "__main__":
    unittest.main()
