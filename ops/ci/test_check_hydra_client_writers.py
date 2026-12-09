"""check-hydra-client-writers.py refuses a Hydra OAuth2 client write that an
include of roles/ory/tasks/hub-only.yml and an assert using the
hydra_client_id_uuid_shaped filter do not both precede, and accepts one they do."""
import importlib.util
import tempfile
import textwrap
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "check_hydra_client_writers", Path(__file__).with_name("check-hydra-client-writers.py"))
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)

WRITE = """
- name: create the client
  ansible.builtin.uri:
    url: "{{ hydra }}/admin/clients"
    method: POST
"""
READ = """
- name: read the client
  ansible.builtin.uri:
    url: "{{ hydra }}/admin/clients/x"
"""
GATE_ROLE = """
- name: only at the hub
  ansible.builtin.include_tasks: "{{ role_path }}/../ory/tasks/hub-only.yml"
  vars: {ory_hub_only_tool: x}
"""
ID_CHECK = """
- name: the client id is not shaped like a UUID
  ansible.builtin.assert:
    that:
      - not (x_client_id | hydra_client_id_uuid_shaped)
"""
OTHER_ASSERT = """
- name: some other assert
  ansible.builtin.assert:
    that:
      - x_client_id | length > 0
"""
GATED = GATE_ROLE + ID_CHECK


def scan(files):
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        for rel, text in files.items():
            p = root / "ops" / "ansible" / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(textwrap.dedent(text))
        return check.scan(root)


def test_an_ungated_role_write_is_refused():
    bad = scan({"roles/x/tasks/main.yml": ID_CHECK + READ + WRITE})
    assert len(bad) == 1 and "create the client" in bad[0] and "hub-only.yml" in bad[0]


def test_a_gate_before_the_write_passes():
    assert scan({"roles/x/tasks/main.yml": GATED + READ + WRITE}) == []


def test_a_gate_after_the_write_is_refused():
    assert len(scan({"roles/x/tasks/main.yml": ID_CHECK + WRITE + GATE_ROLE})) == 1


def test_a_write_inside_a_block_after_the_gate_passes():
    block = "- name: b\n  block:\n" + textwrap.indent(WRITE, "    ")
    assert scan({"roles/x/tasks/main.yml": GATED + block}) == []


def test_a_play_gated_in_pre_tasks_passes_and_ungated_is_refused():
    gate = "    - name: g\n      ansible.builtin.include_tasks: roles/ory/tasks/hub-only.yml\n" + textwrap.indent(ID_CHECK, "    ")
    write = textwrap.indent(WRITE, "    ")
    gated = f"- hosts: all\n  pre_tasks:\n{gate}  tasks:\n{write}"
    ungated = f"- hosts: all\n  tasks:\n{write}"
    assert scan({"p.yml": gated}) == []
    assert len(scan({"p.yml": ungated})) == 2  # neither the gate nor the id assert


def test_reads_alone_pass():
    assert scan({"roles/x/tasks/main.yml": READ}) == []


def test_a_play_file_with_an_fqcn_import_playbook_is_read_as_plays():
    write = textwrap.indent(WRITE, "    ")
    for key in ("import_playbook", "ansible.builtin.import_playbook", "ansible.legacy.import_playbook"):
        text = f"- {key}: other.yml\n- hosts: all\n  tasks:\n{write}"
        assert len(scan({"p.yml": text})) == 2, key  # neither the gate nor the id assert


def test_a_file_that_does_not_parse_fails_the_check():
    bad = scan({"roles/x/tasks/main.yml": "- name: [unclosed\n"})
    assert len(bad) == 1 and "does not parse" in bad[0]


def test_a_write_with_no_id_assert_is_refused():
    bad = scan({"roles/x/tasks/main.yml": GATE_ROLE + WRITE})
    assert len(bad) == 1 and "hydra_client_id_uuid_shaped" in bad[0]


def test_an_assert_without_the_filter_does_not_count():
    assert len(scan({"roles/x/tasks/main.yml": GATE_ROLE + OTHER_ASSERT + WRITE})) == 1


def test_an_id_assert_after_the_write_is_refused():
    assert len(scan({"roles/x/tasks/main.yml": GATE_ROLE + WRITE + ID_CHECK})) == 1


def test_a_write_missing_both_is_reported_for_each():
    assert len(scan({"roles/x/tasks/main.yml": WRITE})) == 2


def test_an_id_assert_with_a_scalar_that_counts():
    scalar = "- name: id\n  assert:\n    that: not (x_client_id | hydra_client_id_uuid_shaped)\n"
    assert scan({"roles/x/tasks/main.yml": GATE_ROLE + scalar + WRITE}) == []


def test_an_id_assert_in_a_plays_pre_tasks_covers_its_tasks():
    gate = "    - name: g\n      ansible.builtin.include_tasks: roles/ory/tasks/hub-only.yml\n"
    write = textwrap.indent(WRITE, "    ")
    text = f"- hosts: all\n  pre_tasks:\n{textwrap.indent(ID_CHECK, '    ')}{gate}  tasks:\n{write}"
    assert scan({"p.yml": text}) == []


def test_the_exempt_writer_needs_the_gate_but_not_the_id_assert():
    play = "- hosts: all\n  tasks:\n"
    gate = "    - name: g\n      ansible.builtin.include_tasks: roles/ory/tasks/hub-only.yml\n"
    write = textwrap.indent(WRITE, "    ")
    assert scan({"trust-sandbox-oidc-client.yml": play + gate + write}) == []
    bad = scan({"trust-sandbox-oidc-client.yml": play + write})
    assert len(bad) == 1 and "hub-only.yml" in bad[0]
