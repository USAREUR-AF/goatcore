//! The key service (keyd) at a joining site.

use super::*;

/// The sha256 digests of the grant-keyd images that know `standby`, oldest
/// first (`ops/goatbuilder/image-features.yaml`); empty when the file is
/// missing. A file that is not that shape is refused (GB-486), never read as
/// an empty list.
fn keyd_standby_images(repo: &Path) -> Result<Vec<String>> {
    const FILE: &str = "ops/goatbuilder/image-features.yaml";
    let Ok(t) = std::fs::read_to_string(repo.join(FILE)) else {
        return Ok(Vec::new());
    };
    let bad = |why: String| -> anyhow::Error {
        goat_errors::coded("GB-486", format!("{FILE} cannot be read: {why}. It lists, under grant-keyd: standby: images:, the sha256 digests of the grant-keyd images that know standby, as a list of strings such as \"sha256:<64 hex>\" (an empty list when none does)")).into()
    };
    let d = serde_yaml::from_str::<serde_yaml::Value>(&t)
        .map_err(|e| bad(format!("it is not YAML ({e})")))?;
    let Some(images) = d
        .get("grant-keyd")
        .and_then(|v| v.get("standby"))
        .and_then(|v| v.get("images"))
    else {
        return Err(bad(
            "it has no grant-keyd: standby: images: list".to_string()
        ));
    };
    let Some(list) = images.as_sequence() else {
        return Err(bad("grant-keyd: standby: images: is not a list".to_string()));
    };
    list.iter()
        .map(|x| {
            let d = x
                .as_str()
                .map(|x| x.trim().trim_start_matches("sha256:").to_ascii_lowercase())
                .filter(|d| d.len() == 64 && d.chars().all(|c| c.is_ascii_hexdigit()));
            d.ok_or_else(|| {
                bad(format!(
                    "{x:?} in grant-keyd: standby: images: is not a sha256 digest"
                ))
            })
        })
        .collect()
}

/// The sha256 digest of the grant-keyd image the site's group pins: its
/// `grant_keyd_image` (the group's files, else `group_vars/all`), as
/// `...@sha256:<digest>`. None when unset or pinned without a digest.
fn keyd_pinned_digest(repo: &Path, site_group: &str) -> Option<String> {
    let image = group_raw(repo, site_group, "grant_keyd_image")
        .or_else(|| group_raw(repo, "all", "grant_keyd_image"))?;
    let (_, d) = image.rsplit_once("@sha256:")?;
    let d = d.trim().trim_end_matches(['"', '\'']).to_ascii_lowercase();
    (d.len() == 64 && d.chars().all(|c| c.is_ascii_hexdigit())).then_some(d)
}

/// Phase 13's key service at a joining site's core node (gate row I3, ADR
/// 1164): grant-keyd in standby, admitted by the site's router and publishing
/// nothing while the founder's key service answers. grant-keyd is
/// single-homed, one writer of `keys/**` per goatnet (ADR 1287;
/// `single_homed_role` in `ops/pins/fleet-pins.yaml`), so the standby is the site's declared state:
/// `grant_keyd_standby: true` in its own group_vars, which every run of the
/// play reads, never an extra-var of this step's. Refused (GB-487) when
/// absent, false (taking over is designed, not built), or set in
/// `group_vars/all`, which would make the founder's a standby too. An image
/// that does not know `standby` refuses the config, so the step runs only
/// when the group pins one that does (`ops/goatbuilder/image-features.yaml`);
/// otherwise a SKIP line names the image to pin, and the join continues.
pub(super) fn key_service(
    ev: &mut Vec<Phase>,
    repo: &Path,
    site: &str,
    site_group: &str,
    node: &str,
    pre: &str,
    inv: &str,
) -> Result<()> {
    let declared = group_value(repo, site_group, "grant_keyd_standby");
    // As Ansible's bool reads it: true, yes, on or 1, in any case.
    let truthy = |v: &serde_yaml::Value| {
        v.as_bool() == Some(true)
            || v.as_i64() == Some(1)
            || v.as_str().is_some_and(|t| {
                ["true", "yes", "on", "1"].contains(&t.trim().to_ascii_lowercase().as_str())
            })
    };
    if group_value(repo, "all", "grant_keyd_standby")
        .as_ref()
        .is_some_and(truthy)
    {
        return Err(goat_errors::coded("GB-487", format!("group_vars/all sets grant_keyd_standby: true, which puts every site's key service in standby, the founder's too, and leaves the goatnet's release-sets with no writer of keys/**. Remove it from group_vars/all and set grant_keyd_standby: true in group_vars/{site_group} alone")).into());
    }
    match &declared {
        Some(v) if truthy(v) => {}
        Some(v) => {
            return Err(goat_errors::coded("GB-487", format!("group_vars/{site_group} sets grant_keyd_standby to {}: {site}'s key service would publish keys/** beside the founder's. grant-keyd has one writer per goatnet (ADR 1287; single_homed_role in ops/pins/fleet-pins.yaml), and a joining site taking over as the writer is designed, not built. Set grant_keyd_standby: true in group_vars/{site_group} (true, yes, on or 1, as Ansible reads it)", serde_yaml::to_string(v).unwrap_or_default().trim())).into());
        }
        None => {
            return Err(goat_errors::coded("GB-487", format!("group_vars/{site_group} does not declare {site}'s key service a standby. grant-keyd has one writer of keys/** per goatnet, the founder's (ADR 1287; single_homed_role in ops/pins/fleet-pins.yaml), and every later run of grant-keyd-deploy.yml for the site reads its group_vars, so the standby is declared there, not passed by join-node. Add grant_keyd_standby: true to group_vars/{site_group}")).into());
        }
    }
    let r = repo.display().to_string();
    let known = keyd_standby_images(repo)?;
    let pinned = keyd_pinned_digest(repo, site_group);
    if pinned.as_ref().is_some_and(|d| known.contains(d)) {
        ev.push(p13("A", &format!("[key service] {site}'s key service in standby (grant-keyd-deploy.yml, grant_keyd_standby: true in group_vars/{site_group}), limited to the node: running and admitted by the site's router, publishing nothing while the founder's answers; taking over is designed, not built"), format!("cd '{r}/ops/ansible' && {pre} {inv} grant-keyd-deploy.yml -e target={site_group} -l {node}")));
        return Ok(());
    }
    let listed = if repo.join("ops/goatbuilder/image-features.yaml").is_file() {
        "lists none yet"
    } else {
        "is not in this checkout"
    };
    let min = known.first().map(|d| format!("grant-keyd@sha256:{d}")).unwrap_or_else(|| format!("a grant-keyd image built with standby (ops/goatbuilder/image-features.yaml {listed})"));
    let pinned_text = pinned
        .map(|d| format!("sha256:{d}"))
        .unwrap_or_else(|| "no digest".to_string());
    let why = format!("[key service] grant-keyd standby: skipped, needs grant_keyd_image >= {min} (group_vars/{site_group} pins {pinned_text}); pin it to add the standby");
    ev.push(p13(
        "SKIP",
        &why,
        format!("echo {}", sh_quote(&format!(">> {why}"))),
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// Gate row I3, ADR 1164: a joining site's core node runs the site's key
    /// service in standby, after its data router (which admits it) and its own
    /// SPIRE server (which issues its SVID): grant-keyd-deploy.yml, limited to
    /// the node, reading the standby the site declares in its own group_vars
    /// (grant-keyd is single-homed: ADR 1287, `single_homed_role` in
    /// ops/pins/fleet-pins.yaml), refused (GB-487) without it; only when the
    /// group pins an image that knows standby, the list of which is refused
    /// (GB-486) when it cannot be read; otherwise a SKIP line names the image
    /// to pin and the join goes on. Other classes run none.
    #[test]
    fn a_joiners_core_node_runs_its_key_service_in_standby() {
        let t = joiner_checkout();
        let gv = t.path().join("ops/ansible/group_vars");
        let core = || plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let refused = || {
            plan(t.path(), &opts("zagros-b", "core", "zagros"))
                .err()
                .and_then(|e| {
                    e.downcast_ref::<goat_errors::Coded>()
                        .map(|c| (c.code.clone(), c.to_string()))
                })
                .expect("refused")
        };
        // The standby is the site's declared state, in its own group_vars, so
        // every later run of the play keeps it: refused when absent, false, or
        // set in group_vars/all (which would make the founder's a standby too).
        std::fs::remove_file(gv.join("zagros_b_hosts/grant_keyd.yml")).unwrap();
        let (c, m) = refused();
        assert_eq!(c, "GB-487", "{m}");
        assert!(
            m.contains("grant_keyd_standby: true") && m.contains("group_vars/zagros_b_hosts"),
            "{m}"
        );
        std::fs::write(
            gv.join("zagros_b_hosts/grant_keyd.yml"),
            "grant_keyd_standby: false\n",
        )
        .unwrap();
        let (c, m) = refused();
        assert_eq!(c, "GB-487", "{m}");
        assert!(m.contains("designed, not built"), "{m}");
        assert!(
            m.contains("true, yes, on or 1"),
            "the values Ansible reads as true are named: {m}"
        );
        // What Ansible's bool reads as true is a standby here too.
        for yes in ["true", "True", "yes", "\"YES\"", "on", "'1'", "1"] {
            std::fs::write(
                gv.join("zagros_b_hosts/grant_keyd.yml"),
                format!("grant_keyd_standby: {yes}\n"),
            )
            .unwrap();
            assert!(
                plan(t.path(), &opts("zagros-b", "core", "zagros")).is_ok(),
                "grant_keyd_standby: {yes}"
            );
        }
        std::fs::write(gv.join("all.yml"), "grant_keyd_standby: \"yes\"\n").unwrap();
        assert_eq!(refused().0, "GB-487", "yes in group_vars/all");
        std::fs::remove_file(gv.join("all.yml")).unwrap();
        std::fs::write(
            gv.join("zagros_b_hosts/grant_keyd.yml"),
            "grant_keyd_standby: true\n",
        )
        .unwrap();
        std::fs::write(gv.join("all.yml"), "grant_keyd_standby: true\n").unwrap();
        let (c, m) = refused();
        assert_eq!(c, "GB-487", "{m}");
        assert!(m.contains("group_vars/all"), "{m}");
        std::fs::remove_file(gv.join("all.yml")).unwrap();
        // Only the core node runs the key service, so only its plan is judged.
        std::fs::remove_file(gv.join("zagros_b_hosts/grant_keyd.yml")).unwrap();
        assert!(plan(t.path(), &opts("zagros-b", "obs", "zagros")).is_ok());
        std::fs::write(
            gv.join("zagros_b_hosts/grant_keyd.yml"),
            "grant_keyd_standby: true\n",
        )
        .unwrap();
        // No image known to carry standby: a SKIP line naming what to pin, and
        // the join goes on to the steps after it.
        let ph = core();
        let skip = ph
            .iter()
            .position(|p| p.kind == "SKIP" && p.label.starts_with("[key service]"))
            .expect("skip line");
        assert!(ph[skip].label.contains("grant-keyd standby: skipped, needs grant_keyd_image >= a grant-keyd image built with standby (ops/goatbuilder/image-features.yaml is not in this checkout)"), "{}", ph[skip].label);
        assert!(ph.iter().all(|p| !p.cmd.contains("grant-keyd-deploy.yml")));
        assert!(
            ph[skip + 1..]
                .iter()
                .any(|p| p.cmd.contains("goat-coredns.yml")),
            "the join continues"
        );
        std::fs::create_dir_all(t.path().join("ops/goatbuilder")).unwrap();
        std::fs::write(
            t.path().join("ops/goatbuilder/image-features.yaml"),
            "grant-keyd:\n  standby:\n    images: []\n",
        )
        .unwrap();
        let ph = core();
        let skip = ph
            .iter()
            .find(|p| p.kind == "SKIP" && p.label.starts_with("[key service]"))
            .expect("skip line");
        assert!(
            skip.label
                .contains("(ops/goatbuilder/image-features.yaml lists none yet)"),
            "{}",
            skip.label
        );
        // A list that cannot be read is refused, not read as empty (GB-486).
        for bad in [
            "grant-keyd: [\n",
            "grant-keyd:\n  standby:\n    images: sha256:abc\n",
            "grant-keyd:\n  standby:\n    images: [7]\n",
        ] {
            std::fs::write(t.path().join("ops/goatbuilder/image-features.yaml"), bad).unwrap();
            let (c, m) = refused();
            assert_eq!(c, "GB-486", "{bad:?}: {m}");
            assert!(m.contains("ops/goatbuilder/image-features.yaml"), "{m}");
        }
        // The list names an image, and the group pins another: still skipped, naming both.
        let (old, new) = ("1".repeat(64), "2".repeat(64));
        std::fs::write(
            t.path().join("ops/goatbuilder/image-features.yaml"),
            format!("grant-keyd:\n  standby:\n    images: [\"sha256:{new}\"]\n"),
        )
        .unwrap();
        std::fs::write(
            t.path()
                .join("ops/ansible/group_vars/zagros_b_hosts/pins.yml"),
            format!("grant_keyd_image: \"ghcr.io/example-org/grant-keyd@sha256:{old}\"\n"),
        )
        .unwrap();
        let ph = core();
        let skip = ph
            .iter()
            .find(|p| p.kind == "SKIP" && p.label.starts_with("[key service]"))
            .expect("skip line");
        assert!(
            skip.label.contains(&format!(">= grant-keyd@sha256:{new}"))
                && skip.label.contains(&format!("pins sha256:{old}")),
            "{}",
            skip.label
        );
        // Pinned to an image that knows standby: the step runs after the router
        // and the site's own SPIRE server, limited to the node, with the site's
        // declared state and no extra-var that would outrank it.
        std::fs::write(
            t.path()
                .join("ops/ansible/group_vars/zagros_b_hosts/pins.yml"),
            format!("grant_keyd_image: \"ghcr.io/{{{{ ghcr_org }}}}/grant-keyd@sha256:{new}\"\n"),
        )
        .unwrap();
        let ph = core();
        let at = |needle: &str| {
            ph.iter()
                .position(|p| p.cmd.contains(needle))
                .unwrap_or_else(|| panic!("no phase runs {needle}"))
        };
        let (spire, router, keyd) = (
            at("spire-deploy.yml -e target=zagros_b_hosts"),
            at("zenoh-deploy.yml"),
            at("grant-keyd-deploy.yml"),
        );
        assert!(spire < router && router < keyd, "{spire} {router} {keyd}");
        assert_eq!((ph[keyd].n, ph[keyd].kind), (13, "A"));
        assert!(
            ph[keyd]
                .cmd
                .ends_with("grant-keyd-deploy.yml -e target=zagros_b_hosts -l node-x"),
            "{}",
            ph[keyd].cmd
        );
        assert!(
            !ph[keyd].cmd.contains("grant_keyd_standby"),
            "{}",
            ph[keyd].cmd
        );
        assert!(
            ph[keyd]
                .label
                .contains("grant_keyd_standby: true in group_vars/zagros_b_hosts"),
            "{}",
            ph[keyd].label
        );
        assert!(plan(t.path(), &opts("zagros-b", "obs", "zagros"))
            .unwrap()
            .iter()
            .all(|p| !p.cmd.contains("grant-keyd-deploy.yml")));
    }
}
