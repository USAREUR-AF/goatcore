# SPDX-License-Identifier: Apache-2.0
"""Render tests for the ory-admin-guard ruleset: the bridge rule admits the
admin ports only on br-ory-admin, the host rule refuses non-root processes
dialing a container address and keeps the loopback publish, with and without
nft conntrack. Where nft and user namespaces exist, each rendering is loaded in
a private network namespace (no host change).

usage: python3 ops/ansible/roles/ory-admin-guard/tests/test_render.py
       python3 -m pytest -q ops/ansible/roles/ory-admin-guard/tests/test_render.py
"""
import pathlib
import shutil
import subprocess
import sys
import tempfile

import jinja2
import yaml

HERE = pathlib.Path(__file__).resolve().parent
ROLE = HERE.parent
REPO = ROLE.parents[3]
NETWORK_TASK = REPO / "ops" / "ansible" / "tasks" / "ory-admin-network.yml"


def _bool(v):
    return v if isinstance(v, bool) else str(v).strip().lower() in ("1", "true", "yes", "on")


def render(name, **extra):
    env = jinja2.Environment(loader=jinja2.FileSystemLoader(str(ROLE / "templates")),
                             undefined=jinja2.StrictUndefined, keep_trailing_newline=True)
    env.filters["bool"] = _bool
    defaults = yaml.safe_load((ROLE / "defaults" / "main.yml").read_text())
    ctx = {"ansible_managed": "managed", **defaults, **extra}
    return env.get_template(name).render(**ctx)


def chain(text, table, name):
    start = text.index(f"table {table} ory_admin_guard {{")
    start = text.index(f"chain {name} {{", start)
    end = text.index("}", text.index("policy accept;", start))
    end = text.index("\t}", end)
    return [l.strip() for l in text[start:end].splitlines()[1:] if l.strip()]


def loads_in_netns(text):
    if not shutil.which("nft") or subprocess.run(["unshare", "-rn", "true"],
                                                 capture_output=True).returncode != 0:
        return None
    with tempfile.NamedTemporaryFile("w", suffix=".nft", delete=False) as f:
        f.write(text)
    try:
        r = subprocess.run(["unshare", "-rn", "nft", "-f", f.name], capture_output=True, text=True)
        return r.returncode, r.stderr
    finally:
        pathlib.Path(f.name).unlink()


def test_bridge_rule_admits_admin_ports_only_on_br_ory_admin():
    text = render("ory-admin-guard.nft.j2", _ory_admin_guard_ct=True)
    assert chain(text, "bridge", "guard") == [
        "type filter hook forward priority -10; policy accept;",
        'meta ibrname != "br-ory-admin" tcp dport { 4434, 4445 } drop',
    ]


def test_host_rule_with_conntrack_keeps_loopback_publish_and_root():
    text = render("ory-admin-guard.nft.j2", _ory_admin_guard_ct=True)
    assert chain(text, "inet", "out") == [
        "type filter hook output priority 10; policy accept;",
        "tcp dport { 4434, 4445 } ct original ip daddr 127.0.0.1 accept",
        'tcp dport { 4434, 4445 } oifname != "lo" meta skuid != 0 drop',
    ]


def test_host_rule_without_conntrack_runs_before_dnat():
    text = render("ory-admin-guard.nft.j2", _ory_admin_guard_ct=False)
    assert chain(text, "inet", "out") == [
        "type filter hook output priority -150; policy accept;",
        'tcp dport { 4434, 4445 } oifname != "lo" meta skuid != 0 drop',
    ]
    assert " ct " not in "\n".join(l for l in text.splitlines() if not l.startswith("#"))


def test_ports_follow_the_variable():
    text = render("ory-admin-guard.nft.j2", _ory_admin_guard_ct=True, ory_admin_guard_ports=[4434])
    assert 'meta ibrname != "br-ory-admin" tcp dport { 4434 } drop' in text
    assert "4445" not in text.split("table bridge", 1)[1]


def test_own_tables_only_never_a_flush():
    text = render("ory-admin-guard.nft.j2", _ory_admin_guard_ct=True)
    code = [l.strip() for l in text.splitlines() if l.strip() and not l.lstrip().startswith("#")]
    assert "flush ruleset" not in text
    tables = {l for l in code if l.startswith(("table ", "delete table "))}
    assert tables == {
        "table bridge ory_admin_guard", "delete table bridge ory_admin_guard",
        "table bridge ory_admin_guard {",
        "table inet ory_admin_guard", "delete table inet ory_admin_guard",
        "table inet ory_admin_guard {",
    }
    for forbidden in ("chain fwd", "chain forward"):
        assert forbidden not in text


def test_bridge_name_matches_the_network_task():
    task = NETWORK_TASK.read_text()
    assert "com.docker.network.bridge.name=br-ory-admin" in task
    assert "--internal" in task
    text = render("ory-admin-guard.nft.j2", _ory_admin_guard_ct=True)
    assert '"br-ory-admin"' in text


def test_unit_loads_before_docker_and_removes_both_tables():
    unit = render("ory-admin-guard.service.j2")
    assert "Before=docker.service" in unit
    assert "ExecStop=-/usr/sbin/nft delete table bridge ory_admin_guard" in unit
    assert "ExecStop=-/usr/sbin/nft delete table inet ory_admin_guard" in unit


def test_both_renderings_load_in_a_private_netns():
    for ct in (True, False):
        res = loads_in_netns(render("ory-admin-guard.nft.j2", _ory_admin_guard_ct=ct))
        if res is None:
            print("  SKIP nft load check (no nft or no user namespaces)")
            return
        assert res[0] == 0, f"ct={ct}: {res[1]}"


if __name__ == "__main__":
    fails = 0
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            try:
                fn()
                print(f"  ok   {name}")
            except Exception as e:  # noqa: BLE001  report every test, then exit 1
                fails += 1
                print(f"  FAIL {name}: {e}")
    print(f"ory-admin-guard render: {'FAILED (' + str(fails) + ')' if fails else 'OK'}")
    sys.exit(1 if fails else 0)
