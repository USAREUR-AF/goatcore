//! An obs machine's one component of the pin table is its agent-only SPIRE
//! agent (spire-agent-deploy.yml), so the obs type lists it in `carries:`. A
//! goatnet whose members include an obs group (a typed member, ADR 1257
//! decision 2) renders spire_agent_image alone into that group's pins.yml;
//! its signed intent records every other component as absent there, declared
//! by the placement; and the group's own stack images, which are not
//! components of the table, are not counted as ungoverned pins. The core
//! group is unchanged. `goatbuilder pins` and ops/pins/generate-pins.py render
//! the same bytes: the same pins.yml and the same intent body (content_hash).

use std::path::{Path, PathBuf};
use std::process::Command;

const CORE: &str = "zagros_hosts";
const OBS: &str = "zagros_obs_hosts";

/// SPIRE's two images as ops/pins/fleet-pins.yaml declares them, and a
/// component no obs machine runs.
const COMPONENTS: &str = "  spire:\n    owns_state: true\n    rollback: none\n    var: spire_server_image\n    ledger_component: spire\n    fleet: ghcr.io/spiffe/spire-server:1.11.2@sha256:0ca091ecef5cbc19f2900a789f68ff5c00a31b056768468c6f2d4c3160a7f03c\n  spire-agent:\n    owns_state: true\n    rollback: none\n    coupled_with: [spire]\n    var: spire_agent_image\n    ledger_component: spire-agent\n    fleet: ghcr.io/spiffe/spire-agent:1.11.2@sha256:7561ee91bfe07812f335d5b9e564bbb2ab77ef601558898a23177f692db15fc1\n  zenoh-router:\n    owns_state: true\n    rollback: pin-revert\n    var: zenoh_router_image\n    deploy_playbook: zenoh-deploy.yml\n    fleet: ghcr.io/example/zenoh@sha256:f8c8076245e2938abdb1d5b8485103eab8d19c95d44bed299222efe6f4019f93\n";

fn real() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), &dest).unwrap();
        }
    }
}

/// A goatnet whose members are its core group and an obs group, the obs
/// group's own vars holding a stack image, with the components above, the
/// real type and family files, and both renderers.
fn tree(root: &Path) {
    let r = real();
    for d in [
        "ops/consistency/python",
        "ops/consistency/schema",
        "ops/goatbuilder/targets",
        "ops/goatbuilder/families",
    ] {
        copy_tree(&r.join(d), &root.join(d));
    }
    std::fs::create_dir_all(root.join("ops/pins")).unwrap();
    for f in [
        "ops/pins/generate-pins.py",
        "ops/pins/parity-capabilities.yaml",
        "ops/pins/unmigrated-pins.txt",
    ] {
        std::fs::copy(r.join(f), root.join(f)).unwrap();
    }
    for g in [CORE, OBS] {
        std::fs::create_dir_all(root.join("ops/ansible/group_vars").join(g)).unwrap();
    }
    std::fs::write(
        root.join("ops/ansible/group_vars")
            .join(OBS)
            .join("vars.yml"),
        "obs_blackbox_image: registry.example.org/blackbox:1\n",
    )
    .unwrap();
    std::fs::write(
        root.join("ops/pins/fleet-pins.yaml"),
        format!("goatnets:\n  zagros:\n    members: [{CORE}, {OBS}]\ncomponents:\n{COMPONENTS}"),
    )
    .unwrap();
    std::fs::write(
        root.join("ops/pins/lite-pins.yaml"),
        "---\ngoatnets: {}\ncomponents: {}\n",
    )
    .unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap()
}

fn pins(root: &Path, group: &str) -> String {
    read(root, &format!("ops/ansible/group_vars/{group}/pins.yml"))
}

fn intent(root: &Path) -> serde_json::Value {
    serde_json::from_str(&read(root, "ops/consistency/intent/zagros/intent.json")).unwrap()
}

fn vars(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with(' ') && l.contains(':'))
        .filter_map(|l| l.split(':').next())
        .filter(|v| v.ends_with("_image"))
        .collect()
}

fn run(c: &mut Command) {
    let o = c.output().unwrap();
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn an_obs_member_carries_the_spire_agent_alone_on_both_avenues() {
    let dir = tempfile::tempdir().unwrap();
    let (rust, py) = (dir.path().join("rust"), dir.path().join("py"));
    tree(&rust);
    tree(&py);
    run(Command::new(env!("CARGO_BIN_EXE_goatbuilder"))
        .current_dir(&rust)
        .args(["pins", "--yes"]));
    run(Command::new("python3")
        .current_dir(&py)
        .arg("ops/pins/generate-pins.py"));
    let reason = format!("placement: {OBS} is a target type's group, which carries spire-agent alone (ops/goatbuilder/targets, ADR 1257 decision 2)");
    for root in [&rust, &py] {
        let at = root.display();
        assert_eq!(vars(&pins(root, OBS)), ["spire_agent_image"], "{at}");
        let core_pins = pins(root, CORE);
        let mut core = vars(&core_pins);
        core.sort();
        assert_eq!(
            core,
            [
                "spire_agent_image",
                "spire_server_image",
                "zenoh_router_image"
            ],
            "{at}: the core group carries every component"
        );
        let doc = intent(root);
        let cell = |c: &str, m: &str| {
            doc["components"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == c)
                .unwrap()["members"][m]
                .clone()
        };
        assert_eq!(cell("spire-agent", OBS)["state"], "resolved", "{at}");
        for c in ["spire", "zenoh-router"] {
            assert_eq!(
                cell(c, OBS),
                serde_json::json!({"state": "absent", "declared": {"scope": OBS, "reason": reason}}),
                "{at}: {c}"
            );
            assert_eq!(cell(c, CORE)["state"], "resolved", "{at}: {c}");
        }
        assert_eq!(
            doc["ungoverned"],
            serde_json::json!([]),
            "{at}: the obs group's stack image is not a pin of the table"
        );
    }
    for g in [CORE, OBS] {
        assert_eq!(pins(&rust, g), pins(&py, g), "{g}");
    }
    assert_eq!(
        intent(&rust)["content_hash"],
        intent(&py)["content_hash"],
        "both avenues hash the same intent body"
    );
}
