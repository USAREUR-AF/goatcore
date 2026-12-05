//! The goatrope type (docs/design/goatbuilder-build-targets.md section 3.8),
//! through the built binary: a machine that runs goatrope beyond the tap, its
//! decode-and-send or its relay. It states its tap as a network tap does (mode,
//! source, ports, management; no default), and two values goatrope's play is
//! written from: the recording (`goatrope_record`) and the sections that make
//! it more than a tap (`goatrope_extra_toml`, its `[[send]]` or `[relay]`). A
//! machine that only records the link is a network tap, so an empty
//! `goatrope_extra_toml` is refused before any phase, as each missing value is.
//! Nothing here reaches a host.

use std::path::Path;
use std::process::Command;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

const TAP: &str = "tap:\n  mode: listen\n  source: mirror-port\n  ports: [eth1]\n  management: eth0\n";
const RECORD: &str = "goatrope_record:\n  ports: [eth1]\n  filter: \"\"\n  file_mb: 50\n  files: 40\n";
const SEND: &str = "goatrope_extra_toml: |\n  [[send]]\n  name = \"feed\"\n  protocol = \"udp\"\n";

/// Goatnet `zagros`, one founder site with goatrope machines, in a checkout
/// with no type files of its own: the binary's are read.
fn checkout() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    write(
        t.path(),
        "ops/goatbuilder/goatbuilder.yaml",
        "schema: goatbuilder/v1\n\
         repo: {source: example-org/example-repo, image_namespace: ghcr.io/example-org}\n\
         components:\n  netbird-mgmt: {declared_in: ops/pins/fleet-pins.yaml}\n\
         environments:\n  - name: zagros\n    converger: push-ansible\n\
         promotion:\n  path:\n    - {name: zagros, kind: rung, environment: zagros}\n\
         deploy: {ssh_user: operator}\n",
    );
    write(t.path(), "ops/ansible/group_vars/zagros_hosts/vars.yml", "goatnet_founder: true\n");
    write(
        t.path(),
        "ops/ansible/inventory/mgmt-hosts.ini",
        "[zagros_hosts]\nmgmt-zagros-01-a\n[zagros_goatrope_hosts]\nrope-1\nrope-2\nrope-3\nrope-4\n",
    );
    // rope-1 sends; rope-2 states no tap; rope-3 only records; rope-4 has no recording.
    write(t.path(), "ops/ansible/host_vars/rope-1.yml", &format!("platform_family: host-class\n{TAP}{RECORD}{SEND}"));
    write(t.path(), "ops/ansible/host_vars/rope-2.yml", &format!("{RECORD}{SEND}"));
    write(t.path(), "ops/ansible/host_vars/rope-3.yml", &format!("{TAP}{RECORD}goatrope_extra_toml: \"\"\n"));
    write(t.path(), "ops/ansible/host_vars/rope-4.yml", &format!("{TAP}{SEND}"));
    let scripts = t.path().join("ops/scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/scripts/inventory-hosts.py"),
        scripts.join("inventory-hosts.py"),
    )
    .unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/ansible/network-tap-machine.yml"),
        t.path().join("ops/ansible/network-tap-machine.yml"),
    )
    .unwrap();
    t
}

/// The exit code, and stdout and stderr together, of one run.
fn run(root: &Path, args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_goatbuilder"))
        .args(["-o", "json", "--yes", args[0], "-C", root.to_str().unwrap()])
        .args(&args[1..])
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", root.join("home"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("GOAT_MESH_PROBE", "0")
        .output()
        .expect("run goatbuilder");
    (
        o.status.code().unwrap_or(-1),
        format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
    )
}

fn join(node: &str) -> Vec<&str> {
    vec!["join-node", "zagros", "--site", "zagros", "--node", node, "--class", "goatrope", "--address", "192.0.2.9", "--dry-run"]
}

#[test]
fn join_node_knows_the_type_and_shows_the_tap_it_reads() {
    let t = checkout();
    let (_, out) = run(t.path(), &join("rope-1"));
    assert!(!out.contains("GB-247"), "goatrope is a type join-node converges: {out}");
    assert!(
        out.contains("rope-1: listen from a mirror-port, fail-open: "),
        "the machine's tap line, as a network tap's: {out}"
    );
    for var in ["goatrope_record", "goatrope_extra_toml"] {
        assert!(!out.contains(&format!("{var} is not set")), "{var} is read from the machine's host_vars: {out}");
    }
}

#[test]
fn a_machine_with_no_tap_is_refused_before_any_phase() {
    let t = checkout();
    let (rc, out) = run(t.path(), &join("rope-2"));
    assert!(rc != 0 && out.contains("GB-380") && out.contains("there is no default"), "{out}");
    assert!(!out.contains("Phase 1"), "refused before any phase: {out}");
}

#[test]
fn a_machine_that_only_records_or_has_no_recording_is_refused_before_any_phase() {
    let t = checkout();
    let (rc, out) = run(t.path(), &join("rope-3"));
    assert!(rc != 0 && out.contains("GB-414") && out.contains("goatrope_extra_toml"), "{out}");
    assert!(out.contains("only records the link is a network tap"), "the refusal says which type such a machine is: {out}");
    assert!(!out.contains("Phase 1"), "refused before any phase: {out}");
    let (rc, out) = run(t.path(), &join("rope-4"));
    assert!(rc != 0 && out.contains("GB-414") && out.contains("goatrope_record"), "{out}");
    assert!(!out.contains("Phase 1"), "refused before any phase: {out}");
}

#[test]
fn doctor_target_reads_each_machines_tap_and_inputs() {
    let t = checkout();
    let (_, out) = run(t.path(), &["doctor", "--target", "goatrope", "--site", "zagros"]);
    assert!(!out.contains("GB-247"), "doctor knows the type: {out}");
    assert!(out.contains("rope-1: listen from a mirror-port, fail-open: "), "{out}");
    assert!(out.contains("goatrope_extra_toml"), "the inputs are rows of the doctor: {out}");
}
