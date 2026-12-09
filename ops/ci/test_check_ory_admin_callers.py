"""check-ory-admin-callers.py: the real tree passes; a compose file, a role or
a script that reaches an Ory admin API off the ory-admin network fails.

Run: `python3 -m pytest -q ops/ci/test_check_ory_admin_callers.py`.
"""

import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CHECK = HERE / "check-ory-admin-callers.py"

JOINED = """services:
  app:
    image: app
    environment:
      KRATOS_ADMIN_URL: http://kratos-admin:4434
    networks:
      - mgmt
      - ory-admin
networks:
  mgmt:
    external: true
  ory-admin:
    external: true
    name: ory-admin
"""


def run(*args):
    return subprocess.run([sys.executable, str(CHECK), *args], capture_output=True, text=True)


def tree(tmp_path, files):
    for rel, text in files.items():
        p = tmp_path / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
    return run("--root", str(tmp_path))


def test_real_tree_passes():
    r = run()
    assert r.returncode == 0, r.stderr


def test_compose_on_ory_admin_passes(tmp_path):
    r = tree(tmp_path, {"ops/compose/x/docker-compose.app.yml": JOINED})
    assert r.returncode == 0, r.stderr


def test_compose_naming_alias_without_joining_fails(tmp_path):
    text = JOINED.replace("      - ory-admin\n", "")
    r = tree(tmp_path, {"ops/compose/x/docker-compose.app.yml": text})
    assert r.returncode == 1 and "does not declare ory-admin" in r.stderr


def test_compose_with_managed_network_of_that_name_fails(tmp_path):
    text = JOINED.replace("  ory-admin:\n    external: true\n", "  ory-admin:\n")
    r = tree(tmp_path, {"ops/compose/x/docker-compose.app.yml": text})
    assert r.returncode == 1, r.stderr


def test_compose_naming_mgmt_name_fails(tmp_path):
    text = JOINED.replace("http://kratos-admin:4434", "http://kratos:4434")
    r = tree(tmp_path, {"ops/compose/x/docker-compose.app.yml": text})
    assert r.returncode == 1 and "names kratos:4434" in r.stderr


def test_comment_lines_are_not_read(tmp_path):
    text = "# reached at http://hydra:4445 once\n" + JOINED
    r = tree(tmp_path, {"ops/compose/x/docker-compose.app.yml": text})
    assert r.returncode == 0, r.stderr


def test_compose_running_its_own_ory_is_skipped(tmp_path):
    text = "services:\n  kratos:\n    image: oryd/kratos:v1.3.1\n  ui:\n    environment:\n      U: http://kratos:4434\n"
    r = tree(tmp_path, {"ops/identity/fixture/docker-compose.yml": text})
    assert r.returncode == 0, r.stderr


def test_role_url_in_defaults_needs_its_compose_template_on_ory_admin(tmp_path):
    files = {
        "ops/ansible/roles/r/defaults/main.yml": 'r_url: "http://hydra-admin:4445"\n',
        "ops/ansible/roles/r/templates/docker-compose.yml.j2":
            "services:\n  r:\n    image: r\n    networks: [mgmt]\nnetworks:\n  mgmt:\n    external: true\n",
    }
    r = tree(tmp_path, files)
    assert r.returncode == 1 and "ops/ansible/roles/r: names an Ory admin alias" in r.stderr
    files["ops/ansible/roles/r/templates/docker-compose.yml.j2"] = JOINED
    assert tree(tmp_path, files).returncode == 0


def test_role_template_for_a_script_on_ory_admin_is_the_scripts_case(tmp_path):
    # relay-health: a compose template for another service, and an env template a timer script
    # reads; the script joins ory-admin with docker run, so the role passes.
    files = {
        "ops/ansible/roles/r/templates/docker-compose.r.yml.j2":
            "services:\n  r:\n    image: r\n    networks: [mgmt]\nnetworks:\n  mgmt:\n    external: true\n",
        "ops/ansible/roles/r/templates/r-publish.env.j2": "URL=http://kratos-admin:4434\n",
        "ops/r/r-publish.sh": 'docker run --rm --network ory-admin curl "$URL"\n',
    }
    assert tree(tmp_path, files).returncode == 0
    # the same env file handed to the compose service is the role's case again
    files["ops/ansible/roles/r/templates/docker-compose.r.yml.j2"] = (
        "services:\n  r:\n    image: r\n    env_file: r-publish.env\n    networks: [mgmt]\n"
        "networks:\n  mgmt:\n    external: true\n")
    r = tree(tmp_path, files)
    assert r.returncode == 1 and "ops/ansible/roles/r: names an Ory admin alias" in r.stderr


def test_role_mgmt_container_name_fails(tmp_path):
    files = {
        "ops/ansible/roles/r/defaults/main.yml": 'r_url: "http://mgmt-host-kratos-1:4434"\n',
        "ops/ansible/roles/r/templates/docker-compose.yml.j2": JOINED,
    }
    r = tree(tmp_path, files)
    assert r.returncode == 1 and "names mgmt-host-kratos-1:4434" in r.stderr


def test_script_needs_network_flag(tmp_path):
    ok = 'docker run --rm --network ory-admin curlimages/curl -fsS "http://kratos-admin:4434/admin/identities"\n'
    assert tree(tmp_path, {"ops/x/pub.sh": ok}).returncode == 0
    r = tree(tmp_path, {"ops/x/pub.sh": ok.replace("--network ory-admin", "--network mgmt")})
    assert r.returncode == 1 and "--network ory-admin" in r.stderr


def test_script_dialing_from_selfservice_ui_passes(tmp_path):
    ok = "docker exec selfservice-ui wget -q -T3 -O /dev/null http://kratos-admin:4434/admin/health/ready\n"
    assert tree(tmp_path, {"ops/x/check.sh": ok}).returncode == 0
    r = tree(tmp_path, {"ops/x/check.sh": ok.replace("selfservice-ui", "traefik")})
    assert r.returncode == 1 and "names an Ory admin alias" in r.stderr


def test_script_dialing_mgmt_name_fails(tmp_path):
    text = 'docker run --rm --network mgmt curlimages/curl -fsS "http://kratos:4434/admin/identities"\n'
    r = tree(tmp_path, {"ops/x/pub.sh": text})
    assert r.returncode == 1 and "names kratos:4434" in r.stderr


def test_script_running_its_own_ory_on_its_own_network_is_skipped(tmp_path):
    own = ('docker network create "$NET"\n'
           'docker run -d --network "$NET" --network-alias kratos "$KRATOS_IMAGE" serve\n'
           'docker run --rm --network "$NET" curlimages/curl -fsS "https://kratos:4434/admin/health/ready"\n')
    assert tree(tmp_path, {"ops/x/probe.sh": own}).returncode == 0
    # Without its own network, the alias proves nothing: the name may resolve on mgmt.
    r = tree(tmp_path, {"ops/x/probe.sh": own.replace('docker network create "$NET"\n', "")})
    assert r.returncode == 1 and "names kratos:4434" in r.stderr
    # A commented-out network create does not count.
    r = tree(tmp_path, {"ops/x/probe.sh": own.replace("docker network create", "# docker network create")})
    assert r.returncode == 1 and "names kratos:4434" in r.stderr

def test_group_vars_mgmt_name_fails(tmp_path):
    r = tree(tmp_path, {"ops/ansible/group_vars/site_hosts/vars.yml": 'portal_kratos_admin_url: "http://kratos:4434"\n'})
    assert r.returncode == 1 and "group_vars" in r.stderr
