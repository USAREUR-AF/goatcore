"""The mitigation play of ADR 1340 (`ops/ansible/mitigate.yml`).

The play reads one component's `mitigation:` stanza from a pin file and throws or
lifts its switch: `--tags mitigate-throw` or `--tags mitigate-lift`, never both, and
nothing without a tag. `firewall-close` runs `goat-mitigate-nft` with the stanza's
ports; `stop` stops and masks the named systemd unit until the lift or a reboot, and
`--tags mitigate-lift` unmasks and starts it. A
switch the play does not carry yet, a component without a stanza, an `exposure: none`
stanza or a missing variable stops the play before any host is changed.

The play runs on localhost with a stand-in for goat-mitigate-nft and for systemctl
that record their arguments; nothing on the machine changes. The switch itself is
proved in network namespaces by ops/ansible/roles/goat-mitigate/tests/netns-behavior.sh.
"""
import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest
import yaml

REPO = Path(__file__).resolve().parent.parent
PLAY = REPO / "ops" / "ansible" / "mitigate.yml"
needs_ansible = pytest.mark.skipif(shutil.which("ansible-playbook") is None, reason="ansible-playbook not installed")

PINS = {
    "components": {
        "zenoh-router": {
            "owns_state": True,
            "rollback": "pin-revert",
            "mitigation": {
                "exposure": "partner",
                "switch": "firewall-close",
                "ports": ["7447/tcp", "7448/tcp"],
                "play": {"playbook": "mitigate.yml", "throw": ["mitigate-throw"], "lift": ["mitigate-lift"]},
                "degrades": "Open sessions to the router are cut.",
                "verify": "nft list table inet goat_mitigate | grep -q zenoh-router",
                "drill": None,
            },
        },
        "example-web": {
            "rollback": "pin-revert",
            "mitigation": {"exposure": "mesh", "switch": "stop", "service": "example-web.service"},
        },
        "republisher": {
            "rollback": "pin-revert",
            "mitigation": {"exposure": "mesh", "switch": "feature-off", "setting": "fed_out_enabled"},
        },
        "docs": {
            "rollback": "pin-revert",
            "mitigation": {"exposure": "mesh", "switch": "route-off", "route": "goat-docs.yml"},
        },
        "bad-route": {
            "rollback": "pin-revert",
            "mitigation": {"exposure": "mesh", "switch": "route-off", "route": "../goat-docs.yml"},
        },
        "collector": {"rollback": "pin-revert", "mitigation": {"exposure": "none"}},
        "bare-port": {"rollback": "pin-revert",
                      "mitigation": {"exposure": "mesh", "switch": "firewall-close", "ports": [7447]}},
        "named-port": {"rollback": "pin-revert",
                       "mitigation": {"exposure": "mesh", "switch": "firewall-close", "ports": ["7447/tcp", "http/tcp"]}},
        "newline-port": {"rollback": "pin-revert",
                         "mitigation": {"exposure": "mesh", "switch": "firewall-close", "ports": ["7447/tcp\n"]}},
        "unstanza": {"rollback": "pin-revert"},
    }
}

STAND_IN = """#!/bin/sh
printf '%s\\n' "$(basename "$0") $*" >> "$GOAT_MITIGATE_TEST_LOG"
echo changed
"""


@pytest.fixture
def env(tmp_path):
    pins = tmp_path / "fleet-pins.yaml"
    pins.write_text(yaml.safe_dump(PINS))
    bindir = tmp_path / "bin"
    bindir.mkdir()
    for name in ("goat-mitigate-nft", "systemctl"):
        p = bindir / name
        p.write_text(STAND_IN)
        p.chmod(0o755)
    log = tmp_path / "calls.log"
    log.touch()
    return {"pins": pins, "bin": bindir, "log": log, "tmp": tmp_path}


def run(env, *extra, component="zenoh-router", hosts="localhost"):
    # target-a is a second name for this machine: a refusal must stop the play on a target
    # host as well as on localhost, where the stanza is read.
    cmd = ["ansible-playbook", "-i", "localhost,target-a,", "-c", "local", str(PLAY),
           "-e", f"goat_mitigate_pins_file={env['pins']}",
           "-e", f"goat_mitigate_nft_path={env['bin'] / 'goat-mitigate-nft'}",
           "-e", "goat_mitigate_install_nft=false",
           "-e", f"goat_mitigate_systemctl={env['bin'] / 'systemctl'}",
           "-e", "goat_mitigate_become=false",
           "-e", f"goat_mitigate_route_dir={env['tmp'] / 'dynamic'}",
           "-e", f"goat_mitigate_route_keep_dir={env['tmp'] / 'kept'}"]
    if component is not None:
        cmd += ["-e", f"goat_mitigate_component={component}"]
    if hosts is not None:
        cmd += ["-e", f"goat_mitigate_hosts={hosts}"]
    cmd += list(extra)
    e = dict(os.environ, GOAT_MITIGATE_TEST_LOG=str(env["log"]), ANSIBLE_NOCOLOR="1")
    r = subprocess.run(cmd, capture_output=True, text=True, env=e, timeout=180)
    return r, env["log"].read_text().splitlines()


@needs_ansible
def test_throw_closes_the_stanzas_ports(env):
    r, calls = run(env, "--tags", "mitigate-throw")
    assert r.returncode == 0, r.stdout + r.stderr
    assert calls == ["goat-mitigate-nft throw zenoh-router 7447/tcp 7448/tcp"]


@needs_ansible
def test_lift_removes_the_components_rules(env):
    r, calls = run(env, "--tags", "mitigate-lift")
    assert r.returncode == 0, r.stdout + r.stderr
    assert calls == ["goat-mitigate-nft lift zenoh-router"]


@needs_ansible
def test_without_a_tag_nothing_runs(env):
    r, calls = run(env)
    assert r.returncode == 0, r.stdout + r.stderr
    assert calls == []


@needs_ansible
def test_both_tags_at_once_are_refused(env):
    r, calls = run(env, "--tags", "mitigate-throw,mitigate-lift")
    assert r.returncode != 0
    assert "one of mitigate-throw or mitigate-lift" in r.stdout
    assert calls == []


@needs_ansible
def test_stop_switch_stops_then_starts_the_unit(env):
    r, calls = run(env, "--tags", "mitigate-throw", component="example-web")
    assert r.returncode == 0, r.stdout + r.stderr
    r, calls = run(env, "--tags", "mitigate-lift", component="example-web")
    assert r.returncode == 0, r.stdout + r.stderr
    assert calls == ["systemctl mask --runtime --now example-web.service",
                     "systemctl unmask --runtime example-web.service",
                     "systemctl start example-web.service"]


@needs_ansible
@pytest.mark.parametrize("component, words", [
    ("republisher", "feature-off"),
    ("bad-route", "without a directory part"),
    ("collector", "exposure: none"),
    ("unstanza", "no mitigation: stanza"),
    ("not-a-component", "not in"),
    ("bare-port", "write each as <number>/tcp or <number>/udp"),
    ("named-port", "declares ports http/tcp"),
    ("newline-port", "write each as <number>/tcp or <number>/udp"),
])
def test_what_the_play_cannot_throw_stops_it(env, component, words):
    r, calls = run(env, "--tags", "mitigate-throw", component=component)
    assert r.returncode != 0
    assert words in r.stdout
    assert calls == []


@needs_ansible
@pytest.mark.parametrize("missing", ["component", "hosts"])
def test_a_missing_variable_stops_it(env, missing):
    kw = {missing: None}
    r, calls = run(env, "--tags", "mitigate-throw", **kw)
    assert r.returncode != 0
    assert f"goat_mitigate_{missing}" in r.stdout
    assert calls == []


@needs_ansible
def test_the_play_passes_syntax_check():
    r = subprocess.run(["ansible-playbook", "--syntax-check", "-i", "localhost,", str(PLAY)],
                       capture_output=True, text=True, timeout=120)
    assert r.returncode == 0, r.stdout + r.stderr


@needs_ansible
@pytest.mark.parametrize("component", ["named-port", "republisher", "collector"])
def test_a_refusal_stops_the_play_on_a_target_host_too(env, component):
    r, calls = run(env, "--tags", "mitigate-throw", component=component, hosts="target-a")
    assert r.returncode != 0
    assert calls == [], r.stdout


@needs_ansible
def test_a_good_stanza_throws_on_a_target_host(env):
    r, calls = run(env, "--tags", "mitigate-throw", hosts="target-a")
    assert r.returncode == 0, r.stdout + r.stderr
    assert calls == ["goat-mitigate-nft throw zenoh-router 7447/tcp 7448/tcp"]

@needs_ansible
def test_a_run_from_goatbuilder_writes_one_mitigation_row_per_action(env):
    row = json.dumps({"goat_mitigate_row": {"operator": "ada", "record": "zenoh-router-20261216T100000Z"}})
    ledger = env["tmp"] / "lib"
    for tag in ("mitigate-throw", "mitigate-lift"):
        r, _ = run(env, "--tags", tag, "-e", row, "-e", f"goat_mitigate_ledger_dir={ledger}")
        assert r.returncode == 0, r.stdout + r.stderr
    rows = [json.loads(l) for l in (ledger / "zenoh-router" / "mitigation.jsonl").read_text().splitlines()]
    assert [x["action"] for x in rows] == ["mitigate-throw", "mitigate-lift"]
    assert {x["operator"] for x in rows} == {"ada"}
    assert {x["record"] for x in rows} == {"zenoh-router-20261216T100000Z"}
    assert all(x["switch"] == "firewall-close" and x["ts"].endswith("Z") for x in rows)
    assert not (ledger / "zenoh-router" / "deploy-history.jsonl").exists()


@needs_ansible
def test_a_run_without_a_row_writes_no_ledger(env):
    ledger = env["tmp"] / "lib"
    r, _ = run(env, "--tags", "mitigate-throw", "-e", f"goat_mitigate_ledger_dir={ledger}")
    assert r.returncode == 0, r.stdout + r.stderr
    assert not ledger.exists()


@needs_ansible
def test_route_off_moves_the_dynamic_file_out_and_back(env):
    dynamic = env["tmp"] / "dynamic"
    dynamic.mkdir()
    (dynamic / "goat-docs.yml").write_text("http: {}\n")
    (dynamic / "other.yml").write_text("http: {}\n")
    r, _ = run(env, "--tags", "mitigate-throw", component="docs")
    assert r.returncode == 0, r.stdout + r.stderr
    assert not (dynamic / "goat-docs.yml").exists()
    assert (env["tmp"] / "kept" / "goat-docs.yml").read_text() == "http: {}\n"
    assert (dynamic / "other.yml").exists()
    r, _ = run(env, "--tags", "mitigate-throw", component="docs")
    assert r.returncode == 0, "a second throw finds the route already off: " + r.stdout
    r, _ = run(env, "--tags", "mitigate-lift", component="docs")
    assert r.returncode == 0, r.stdout + r.stderr
    assert (dynamic / "goat-docs.yml").read_text() == "http: {}\n"
    assert not (env["tmp"] / "kept" / "goat-docs.yml").exists()


@needs_ansible
def test_route_off_refuses_a_route_not_deployed_on_the_host(env):
    (env["tmp"] / "dynamic").mkdir()
    r, _ = run(env, "--tags", "mitigate-throw", component="docs")
    assert r.returncode != 0
    assert "the route is not deployed here" in r.stdout


@needs_ansible
def test_a_lift_keeps_a_route_a_later_deploy_wrote(env):
    dynamic = env["tmp"] / "dynamic"
    dynamic.mkdir()
    (dynamic / "goat-docs.yml").write_text("old: route\n")
    r, _ = run(env, "--tags", "mitigate-throw", component="docs")
    assert r.returncode == 0, r.stdout + r.stderr
    # A deploy between the throw and the lift renders the route again.
    (dynamic / "goat-docs.yml").write_text("new: route\n")
    r, _ = run(env, "--tags", "mitigate-lift", component="docs")
    assert r.returncode == 0, r.stdout + r.stderr
    assert (dynamic / "goat-docs.yml").read_text() == "new: route\n"
    assert not (env["tmp"] / "kept" / "goat-docs.yml").exists()


GOAT_DOCS_CURL = """#!/bin/sh
case " $* " in *" --max-time "*) ;; *) echo "curl without --max-time" >&2; exit 99;; esac
printf '%s' "$GOAT_DOCS_TEST_CODE"
exit "${GOAT_DOCS_TEST_EXIT:-0}"
"""


def goat_docs_verify(tmp_path, route_present, code, curl_exit=0):
    """Run the goat-docs stanza's verify from ops/pins/fleet-pins.yaml on this machine,
    with a stand-in curl that prints `code` and exits `curl_exit`; the verify's exit is
    what goatbuilder reads."""
    pins = yaml.safe_load((REPO / "ops" / "pins" / "fleet-pins.yaml").read_text())
    verify = pins["components"]["goat-docs"]["mitigation"]["verify"]
    dynamic = tmp_path / "dynamic"
    dynamic.mkdir(exist_ok=True)
    route = dynamic / "goat-docs.yml"
    if route_present:
        route.write_text("http: {}\n")
    elif route.exists():
        route.unlink()
    verify = verify.replace(
        """{{ traefik_dynamic_dir | default("/etc/traefik/dynamic") }}""", str(dynamic)
    ).replace(
        """{{ goat_docs_hostname | default("docs." ~ site_id ~ "." ~ site_dns_zone) }}""",
        "docs.example.test",
    )
    assert "{{" not in verify, verify
    bindir = tmp_path / "bin"
    bindir.mkdir(exist_ok=True)
    for name, body in (("curl", GOAT_DOCS_CURL), ("sleep", "#!/bin/sh\nexit 0\n")):
        p = bindir / name
        p.write_text(body)
        p.chmod(0o755)
    e = dict(os.environ, PATH=f"{bindir}:{os.environ['PATH']}", GOAT_DOCS_TEST_CODE=code,
             GOAT_DOCS_TEST_EXIT=str(curl_exit))
    return subprocess.run(["sh", "-c", verify], capture_output=True, text=True, env=e, timeout=60)


@pytest.mark.parametrize("route_present, code, curl_exit, exit", [
    (False, "404", 0, 0),    # thrown: the route is gone and Traefik answers 404
    (True, "404", 0, 1),     # lifted: the route is back
    (False, "503", 0, 2),    # no answer either way: neither thrown nor lifted
    (False, "000", 28, 2),   # curl timed out or could not connect
    (False, "404", 28, 2),   # 404 headers came, then the body timed out
])
def test_goat_docs_verify_answers_thrown_lifted_or_no_answer(
    tmp_path, route_present, code, curl_exit, exit
):
    r = goat_docs_verify(tmp_path, route_present, code, curl_exit)
    assert r.returncode == exit, r.stdout + r.stderr
