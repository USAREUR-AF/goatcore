"""The Kratos and Hydra admin APIs are reached by containers only on the
internal ory-admin network, under network-scoped aliases.

Kratos and Hydra stay on mgmt for Traefik and postgres-a, and keep their
127.0.0.1 admin publishes for host jobs; they also join ory-admin as
kratos-admin and hydra-admin. selfservice-ui and Kratos's own call to Hydra use
those aliases. ory-admin is declared external in the compose files and created
internal, on bridge br-ory-admin, by ops/ansible/tasks/ory-admin-network.yml,
which ory-deploy.yml runs before the Ory role. Every other compose file is held
to the same rule by ops/ci/check-ory-admin-callers.py, run here on the tree.

Run: python3 -m pytest -q tests/test_ory_admin_network.py
"""
from pathlib import Path
import subprocess
import sys

import yaml

ROOT = Path(__file__).resolve().parents[1]
COMPOSE = ROOT / "ops/compose/mgmt-host/docker-compose.ory.yml"
KRATOS_YAML = ROOT / "ops/ansible/roles/ory/templates/ory/kratos.yaml.j2"
NETWORK_TASK = ROOT / "ops/ansible/tasks/ory-admin-network.yml"
ORY_DEPLOY = ROOT / "ops/ansible/ory-deploy.yml"


def compose():
    return yaml.safe_load(COMPOSE.read_text())


def networks(svc):
    n = svc.get("networks", [])
    return {k: (v or {}) for k, v in n.items()} if isinstance(n, dict) else {k: {} for k in n}


def test_kratos_and_hydra_on_ory_admin_with_aliases_and_still_on_mgmt():
    svcs = compose()["services"]
    for name, alias in (("kratos", "kratos-admin"), ("hydra", "hydra-admin")):
        n = networks(svcs[name])
        assert "mgmt" in n, name
        assert n["ory-admin"].get("aliases") == [alias], (name, n)


def test_admin_publishes_stay_on_loopback():
    svcs = compose()["services"]
    assert "127.0.0.1:${KRATOS_ADMIN_HOST_PORT:-4434}:4434" in svcs["kratos"]["ports"]
    assert "127.0.0.1:${HYDRA_ADMIN_HOST_PORT:-4445}:4445" in svcs["hydra"]["ports"]
    for svc in svcs.values():
        for p in svc.get("ports", []):
            assert str(p).startswith("127.0.0.1:"), p


def test_ory_admin_is_external_and_created_internal_on_its_bridge():
    assert compose()["networks"]["ory-admin"] == {"external": True, "name": "ory-admin"}
    tasks = yaml.safe_load(NETWORK_TASK.read_text())
    argv = next(t["ansible.builtin.command"]["argv"] for t in tasks
                if "create" in t.get("ansible.builtin.command", {}).get("argv", []))
    assert argv[:3] == ["docker", "network", "create"]
    assert "--internal" in argv
    assert argv[argv.index("--opt") + 1] == "com.docker.network.bridge.name=br-ory-admin"
    assert argv[-1] == "ory-admin"


def test_ory_deploy_creates_the_network_and_loads_the_guard_before_ory():
    play = yaml.safe_load(ORY_DEPLOY.read_text())[0]
    assert any(t.get("ansible.builtin.import_tasks") == "tasks/ory-admin-network.yml"
               for t in play["pre_tasks"])
    roles = [r["role"] if isinstance(r, dict) else r for r in play["roles"]]
    assert roles.index("ory-admin-guard") < roles.index("ory")


def test_selfservice_ui_uses_the_aliases_and_joins_ory_admin():
    ui = compose()["services"]["selfservice-ui"]
    env = ui["environment"]
    assert env["KRATOS_ADMIN_URL"] == "http://kratos-admin:4434"
    assert env["HYDRA_ADMIN_URL"] == "http://hydra-admin:4445"
    assert {"mgmt", "ory-admin"} <= set(networks(ui))


def test_only_kratos_hydra_and_the_ui_join_ory_admin():
    joined = {n for n, s in compose()["services"].items() if "ory-admin" in networks(s)}
    assert joined == {"kratos", "hydra", "selfservice-ui"}


def test_kratos_reaches_hydra_admin_and_names_itself_by_alias():
    text = KRATOS_YAML.read_text()
    assert "base_url: http://kratos-admin:4434/" in text
    assert "url: http://hydra-admin:4445" in text
    assert "http://hydra:4445" not in text and "http://kratos:4434" not in text


def test_every_other_caller_joins_ory_admin():
    r = subprocess.run([sys.executable, str(ROOT / "ops/ci/check-ory-admin-callers.py")],
                       capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
