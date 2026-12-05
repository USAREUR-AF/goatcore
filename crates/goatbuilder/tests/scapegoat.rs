//! The scapegoat type (docs/design/goatbuilder-build-targets.md section 3.2),
//! through the built binary: the type is in the binary, `join-node` builds the
//! machine by push, the families it accepts are held, and with no release pin
//! phase 13 is a declared skip that says the machine speaks to no sensor. Every
//! run is a dry run, and nothing reaches a host.

use std::path::Path;
use std::process::Command;

const GROUP: &str = "zagros_scapegoat_hosts";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Goatnet `zagros`, one founder site with one scapegoat machine of the family
/// given, in a checkout with no type files of its own.
fn checkout(family: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "ops/goatbuilder/goatbuilder.yaml", "schema: goatbuilder/v1\nrepo: {source: example-org/example-repo, image_namespace: ghcr.io/example-org}\ncomponents:\n  netbird-mgmt: {declared_in: ops/pins/fleet-pins.yaml}\nenvironments:\n  - name: zagros\n    converger: push-ansible\npromotion:\n  path:\n    - {name: zagros, kind: rung, environment: zagros}\ndeploy: {ssh_user: operator}\n");
    write(t.path(), "ops/ansible/group_vars/zagros_hosts/vars.yml", "goatnet_founder: true\n");
    write(t.path(), "ops/ansible/inventory/mgmt-hosts.ini", &format!("[zagros_hosts]\nmgmt-zagros-01-a\n[{GROUP}]\nspeaker-1\n"));
    write(t.path(), "ops/ansible/host_vars/speaker-1.yml", &format!("platform_family: {family}\n"));
    let s = t.path().join("ops/scripts");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/scripts/inventory-hosts.py"), s.join("inventory-hosts.py")).unwrap();
    t
}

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
        .unwrap();
    (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

const JOIN: [&str; 11] = ["join-node", "zagros", "--site", "zagros", "--node", "speaker-1", "--class", "scapegoat", "--address", "192.0.2.9", "--dry-run"];

fn rows(out: &str) -> Vec<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_str(out).unwrap_or_else(|e| panic!("{e}: {out}"));
    v["checks"].as_array().unwrap().clone()
}

fn phases(out: &str) -> Vec<String> {
    rows(out).iter().filter(|r| r["name"] == "phase").map(|r| r["detail"].as_str().unwrap().to_string()).collect()
}

#[test]
fn with_no_pin_join_node_builds_the_machine_and_says_it_speaks_to_no_sensor() {
    for family in ["small-computer", "host-class"] {
        let t = checkout(family);
        let (rc, out) = run(t.path(), &JOIN);
        assert_eq!(rc, 0, "{out}");
        assert!(out.contains(&format!("-e target={GROUP}")), "the machine's own group throughout: {out}");
        assert!(phases(&out).iter().any(|p| p.starts_with("=== Phase 13 [SKIP] [scapegoat]")), "{out}");
        assert!(out.contains("nothing is installed, and this machine speaks to no sensor: this checkout has no ops/pins/fleet-pins.yaml, so scapegoat has no pin"), "{out}");
        assert!(!out.contains("scapegoat-deploy.yml"), "{out}");
    }
}

#[test]
fn a_family_the_type_does_not_accept_is_refused() {
    for family in ["cloud", "phone"] {
        let (rc, out) = run(checkout(family).path(), &JOIN);
        assert!(rc != 0 && out.contains("GB-376") && !out.contains("=== Phase"), "{family}: {out}");
    }
}

#[test]
fn doctor_target_names_the_encrypted_root_and_the_missing_pin() {
    let t = checkout("host-class");
    let (_, out) = run(t.path(), &["doctor", "--target", "scapegoat", "--site", "zagros"]);
    let r = rows(&out);
    let c = r.iter().find(|x| x["name"] == "component scapegoat").unwrap_or_else(|| panic!("{out}"));
    assert!(c["detail"].as_str().unwrap().contains("scapegoat has no pin"), "{c}");
    let e = r.iter().find(|x| x["name"] == "encryption").unwrap_or_else(|| panic!("{out}"));
    assert!(e["detail"].as_str().unwrap().contains("scapegoat requires an encrypted root"), "{e}");
}
