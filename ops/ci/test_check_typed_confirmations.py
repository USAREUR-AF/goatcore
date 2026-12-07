"""check-typed-confirmations.py refuses a group_vars, host_vars or inventory
assignment of a typed confirmation with a non-empty value, in a file of any
extension, and a role default that is not empty. It accepts everything else:
an empty default, a task condition, a doc, or any value outside those
directories."""
import importlib.util
import tempfile
import textwrap
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "check_typed_confirmations", Path(__file__).with_name("check-typed-confirmations.py"))
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)

NAME = "minio_retire_ack_locked_data"
OTHER_NAMES = ("audit_subscriber_confirm_store_move", "audit_subscriber_return_accept_rustfs_only_events",
               "rustfs_cutover_confirm_stop_first_writer", "rustfs_cutover_return_accept_rustfs_only_events")


def scan(files):
    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        for rel, text in files.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(textwrap.dedent(text))
        return check.scan(root)


def test_a_group_vars_assignment_is_refused():
    bad = scan({f"group_vars/zagros_hosts/retire.yml": f'{NAME}: "zagros"\n'})
    assert len(bad) == 1 and NAME in bad[0]


def test_a_host_vars_assignment_is_refused():
    bad = scan({f"host_vars/node-a.yml": f'{NAME}: node-a\n'})
    assert len(bad) == 1 and NAME in bad[0]


def test_an_inventory_ini_assignment_is_refused():
    bad = scan({"inventory/mgmt-hosts.ini": f"[zagros_hosts:vars]\n{NAME}=zagros\n"})
    assert len(bad) == 1 and NAME in bad[0]


def test_an_inventory_ini_host_line_assignment_is_refused():
    bad = scan({"inventory/mgmt-hosts.ini": f"[zagros_hosts]\nnode-a ansible_host=10.0.0.1 {NAME}=zagros\n"})
    assert len(bad) == 1 and NAME in bad[0]


def test_an_inventory_yaml_assignment_is_refused():
    text = f"""\
    all:
      children:
        zagros_hosts:
          vars:
            {NAME}: zagros
    """
    bad = scan({"inventory/doors.yaml": text})
    assert len(bad) == 1 and NAME in bad[0]


def test_every_name_is_checked():
    for name in OTHER_NAMES:
        bad = scan({"group_vars/zagros_hosts/retire.yml": f'{name}: "zagros"\n'})
        assert len(bad) == 1 and name in bad[0], name


def test_an_empty_string_in_group_vars_passes():
    assert scan({"group_vars/zagros_hosts/retire.yml": f'{NAME}: ""\n'}) == []


def test_a_null_in_group_vars_passes():
    assert scan({"group_vars/zagros_hosts/retire.yml": f'{NAME}: ~\n'}) == []


def test_a_role_default_with_an_empty_value_passes():
    assert scan({"roles/minio-retire/defaults/main.yml": f'{NAME}: ""\n'}) == []


def test_a_task_condition_outside_group_vars_passes():
    text = f"""\
    - name: gates | locked data needs the site's name
      ansible.builtin.assert:
        that:
          - {NAME} | string == site_id
    """
    assert scan({"roles/minio-retire/tasks/gates-locked-data.yml": text}) == []


def test_a_doc_outside_group_vars_passes():
    assert scan({"docs/operations/object-store-migration.md": f"Pass `-e {NAME}=<site id>`.\n"}) == []


def test_a_file_outside_the_scoped_directories_with_a_real_value_passes():
    assert scan({"ops/ansible/minio-retire.yml": f'{NAME}: "zagros"\n'}) == []


def test_a_file_that_does_not_parse_fails_the_check():
    bad = scan({"group_vars/zagros_hosts/retire.yml": "- name: [unclosed\n"})
    assert len(bad) == 1 and "does not parse" in bad[0]


def test_the_two_stage_level_names_are_checked_in_inventory_too():
    for name in ("rustfs_cutover_confirm_stop_first_writer", "rustfs_cutover_return_accept_rustfs_only_events"):
        bad = scan({"inventory/mgmt-hosts.ini": f"[all:vars]\n{name}=zagros\n"})
        assert len(bad) == 1 and name in bad[0], name


def test_an_ini_all_vars_assignment_with_spaces_is_refused():
    bad = scan({"inventory/mgmt-hosts.ini": f"[all:vars]\nsite_id=zagros\n{NAME} = zagros\n"})
    assert len(bad) == 1 and NAME in bad[0] and ":3:" in bad[0]


def test_an_extensionless_inventory_file_is_refused():
    bad = scan({"inventory/mgmt-hosts": f"[zagros_hosts]\nnode-a ansible_host=192.0.2.10\n\n[zagros_hosts:vars]\n{NAME}=zagros\n"})
    assert len(bad) == 1 and NAME in bad[0]


def test_an_extensionless_inventory_file_with_an_empty_value_passes():
    assert scan({"inventory/mgmt-hosts": f"[all:vars]\n{NAME}=\n"}) == []


def test_a_group_vars_json_assignment_is_refused():
    bad = scan({"group_vars/zagros_hosts/retire.json": f'{{"site_id": "zagros", "{NAME}": "zagros"}}\n'})
    assert len(bad) == 1 and NAME in bad[0]


def test_a_group_vars_json_with_an_empty_value_passes():
    assert scan({"group_vars/zagros_hosts/retire.json": f'{{"{NAME}": ""}}\n'}) == []


def test_an_extensionless_group_vars_file_is_refused():
    bad = scan({"group_vars/zagros_hosts": f'site_id: zagros\n{NAME}: "zagros"\n'})
    assert len(bad) == 1 and NAME in bad[0]


def test_an_extensionless_group_vars_file_that_is_not_yaml_is_still_scanned():
    bad = scan({"group_vars/zagros_hosts/retire": f"site_id: [zagros\n{NAME}: zagros\n"})
    assert len(bad) == 1 and NAME in bad[0]


def test_a_json_file_that_does_not_parse_fails_the_check():
    bad = scan({"group_vars/zagros_hosts/retire.json": '{"site_id": \n'})
    assert len(bad) == 1 and "does not parse" in bad[0]


def test_a_non_empty_role_default_is_refused():
    bad = scan({"roles/rustfs-cutover/defaults/main.yml": 'rustfs_cutover_confirm_stop_first_writer: "zagros"\n'})
    assert len(bad) == 1 and "rustfs_cutover_confirm_stop_first_writer" in bad[0] and "role default" in bad[0]


def test_a_non_empty_role_default_under_a_nested_roles_tree_is_refused():
    bad = scan({"ops/ansible/roles/minio-retire/defaults/main.yml": f"{NAME}: \"{{{{ site_id }}}}\"\n"})
    assert len(bad) == 1 and NAME in bad[0]


def test_an_empty_role_default_for_every_name_passes():
    text = "".join(f'{name}: ""\n' for name in (NAME,) + OTHER_NAMES)
    assert scan({"ops/ansible/roles/any/defaults/main.yml": text}) == []


def test_the_check_exits_one_on_a_finding_and_zero_on_a_clean_tree(tmp_path):
    (tmp_path / "group_vars").mkdir()
    (tmp_path / "group_vars" / "all").write_text(f'{NAME}: ""\n')
    assert check.main(["--root", str(tmp_path)]) == 0
    (tmp_path / "group_vars" / "all").write_text(f"{NAME}: zagros\n")
    assert check.main(["--root", str(tmp_path)]) == 1
