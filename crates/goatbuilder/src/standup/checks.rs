//! The checks a stand-up runs before its first phase.

use super::*;

/// `standup` on real hosts: the plan, printed; executed unless `--dry-run`.
/// Before any phase: each of the site's machines that declares a platform
/// family is one its type accepts (GB-376), and, for a run, every play the
/// site's optional machines converge with is in this tree (GB-377).
/// A founder's CA id is one value (GB-617): `mint-site-certs.sh` makes the CA
/// the site's cert manifest names (`ca.ca_id`), and phase 12 signs the portal's
/// certificate under `goat_ca_id` in the site's group_vars
/// (`portal_cert_sign_ca_id`). When both are set and differ, refuse before the
/// first phase, naming both files and values. A goatlite renders its own
/// group_vars and a joiner trusts its founder's CA, so neither is judged here;
/// a missing manifest is phase 4's to refuse.
pub(super) fn check_ca_id(repo: &Path, s: &Site) -> Result<()> {
    if s.joiner || s.lite {
        return Ok(());
    }
    let manifest_rel = format!("ops/enrollment/manifests/{}-certs.yaml", s.site);
    let Some(ca_id) = std::fs::read_to_string(repo.join(&manifest_rel))
        .ok()
        .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
        .and_then(|m| {
            m.get("ca")?
                .get("ca_id")?
                .as_str()
                .map(|v| v.trim().to_string())
        })
        .filter(|v| !v.is_empty())
    else {
        return Ok(());
    };
    let dir = format!("ops/ansible/group_vars/{}", s.group);
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(repo.join(&dir))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    for f in files {
        // A templated value is Ansible's to resolve, not a CA id to compare.
        let Some(v) = gv_value(&f, "goat_ca_id").filter(|v| !v.contains("{{")) else {
            continue;
        };
        if v != ca_id {
            let vars_rel = format!(
                "{dir}/{}",
                f.file_name().unwrap_or_default().to_string_lossy()
            );
            return Err(goat_errors::coded(
                "GB-617",
                format!("{vars_rel} sets goat_ca_id: {v}, and {manifest_rel} names the site's CA ca.ca_id: {ca_id}. Phase 12 signs the portal's certificate under goat_ca_id, so both must name the CA mint-site-certs.sh made: set goat_ca_id in {vars_rel} to {ca_id}"),
            )
            .into());
        }
        return Ok(());
    }
    Ok(())
}

pub(super) fn check_targets(repo: &Path, s: &Site, o: &Options) -> Result<()> {
    let gv = repo
        .join("ops/ansible/group_vars")
        .join(&s.group)
        .join("vars.yml");
    let declared: Vec<_> = s
        .targets
        .phase_14()
        .filter(|(_, k)| {
            matches!(
                gv_value(&gv, &k.declared_by).as_deref(),
                Some("True" | "true")
            )
        })
        .map(|(t, _)| t)
        .collect();
    let obs = s.targets.require("obs")?;
    if targets::any_family_declared(repo) {
        let built = std::iter::once(s.targets.require("core")?)
            .chain(s.obs.then_some(obs))
            .chain(declared.iter().copied());
        for t in built {
            for node in inventory_hosts(repo, &[&t.group(&s.site)], false) {
                s.targets
                    .check_family_in_group(repo, t, &s.site, &node, s.joiner)?;
            }
        }
    }
    // A service a type lists that it cannot have, before any phase (GB-384),
    // for the machines of the type phase 14 builds here.
    if in_range(14, o) && !o.obs_only {
        for t in declared
            .iter()
            .filter(|t| !inventory_hosts(repo, &[&t.group(&s.site)], false).is_empty())
        {
            for c in &t.services {
                let group = t.group(&s.site);
                if let crate::services::Service::Pinned(_) =
                    crate::services::on(repo, &t.name, c, o.env, &group)?
                {
                    // A run that would stop at phase 14 for a missing --ack
                    // stops here, before phase 1.
                    if let (false, (_, Some(why))) = (
                        o.dry_run,
                        crate::services::deploy_command(
                            repo,
                            &s.repo,
                            "standup",
                            c,
                            &crate::services::Onto {
                                goatnet: o.env,
                                group: &group,
                                node: None,
                            },
                            o.ack,
                        ),
                    ) {
                        return Err(crate::services::ack_refusal(why));
                    }
                }
            }
        }
    }
    if o.dry_run {
        return Ok(());
    }
    // A machine phase 14 builds has the inputs its type needs (GB-414), before
    // any phase of the run.
    if in_range(14, o) && !o.obs_only {
        for t in &declared {
            for node in inventory_hosts(repo, &[&t.group(&s.site)], false) {
                s.targets.declarations(repo, t, &s.site, &node)?;
            }
        }
    }
    targets::unverified_refusal(repo)?;
    // The legs of an obs host start at phases 2 and 9.
    if s.obs && (in_range(2, o) || in_range(9, o)) {
        if let Some(e) = targets::missing_play_refusal(
            repo,
            &obs.name,
            s.obs_legs.iter().flatten(),
            ". --skip-obs stands the site up without its obs host",
        ) {
            return Err(e);
        }
    }
    if in_range(14, o) && !o.obs_only {
        for t in declared
            .iter()
            .filter(|t| !inventory_hosts(repo, &[&t.group(&s.site)], false).is_empty())
        {
            let plays = || {
                t.phases
                    .iter()
                    .filter(|e| e.applies(s.joiner))
                    .flat_map(|e| &e.plays)
            };
            if let Some(e) = targets::missing_play_refusal(
                repo,
                &t.name,
                plays(),
                ". Phases 1 to 13 run without it: --to 13",
            ) {
                return Err(e);
            }
            if let Some(e) = targets::source_refusal(repo, t, plays()) {
                return Err(e);
            }
        }
    }
    Ok(())
}

/// A site that declares `goatnet_founder: false` joins a goatnet that already
/// has a founder, and its first machine is join-node's (phases 1 to 15), as is
/// every further machine there; standup builds a founder site only. Refused
/// before phase 1, so nothing is planned or run, and the refusal names the
/// command to run instead.
pub(super) fn refuse_a_joiner(repo: &Path, env: &str, site: &str) -> Result<()> {
    let group = format!("{}_hosts", site.replace('-', "_"));
    let gv = repo
        .join("ops/ansible/group_vars")
        .join(&group)
        .join("vars.yml");
    if !gv_matches(&gv, "goatnet_founder", "false") {
        return Ok(());
    }
    Err(goat_errors::coded(
        "GB-611",
        format!("group_vars/{group}/vars.yml declares goatnet_founder: false, so {site} joins a goatnet that has a founder: join-node builds its first machine and every later one, and standup builds only a founder site. Run: goatbuilder join-node {env} --site {site} --node <first core> --class core --dry-run, then the same without --dry-run (docs/tutorials/02-first-federated-node.md)"),
    )
    .into())
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// A joining site's first machine is join-node's (phases 1 to 15), so standup
    /// refuses a site that declares goatnet_founder: false before phase 1 and
    /// names the join-node command; a founder, and a site with no group_vars yet,
    /// go on to the plan.
    #[test]
    fn standup_refuses_a_joining_site_and_names_join_node() {
        let repo = crate::testdir::path("gb-joiner-refused-");
        let gv = repo.join("ops/ansible/group_vars/pasture_b_hosts");
        std::fs::create_dir_all(&gv).unwrap();
        assert!(
            refuse_a_joiner(&repo, "pasture", "pasture-b").is_ok(),
            "no group_vars yet"
        );
        std::fs::write(gv.join("vars.yml"), "goatnet_founder: true\n").unwrap();
        assert!(
            refuse_a_joiner(&repo, "pasture", "pasture-b").is_ok(),
            "a founder"
        );
        std::fs::write(
            gv.join("vars.yml"),
            "goatnet_founder: false\njoin_founder_site: pasture\n",
        )
        .unwrap();
        let e = refuse_a_joiner(&repo, "pasture", "pasture-b").expect_err("a joiner is refused");
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-611"),
            "{e}"
        );
        assert!(
            e.to_string().contains(
                "goatbuilder join-node pasture --site pasture-b --node <first core> --class core"
            ),
            "{e}"
        );
        std::fs::remove_dir_all(&repo).ok();
    }

    /// A checkout for check_targets: the inventory script, an inventory, and
    /// the site's group_vars.
    fn targets_tree(vars: &str, inventory: &str) -> crate::testdir::Held<std::path::PathBuf> {
        let repo = crate::testdir::path("gb-check-targets-");
        for d in [
            "ops/scripts",
            "ops/ansible/inventory",
            "ops/ansible/group_vars/pasture_hosts",
        ] {
            std::fs::create_dir_all(repo.join(d)).unwrap();
        }
        std::fs::copy(
            repo_root().join("ops/scripts/inventory-hosts.py"),
            repo.join("ops/scripts/inventory-hosts.py"),
        )
        .unwrap();
        std::fs::write(repo.join("ops/ansible/inventory/mgmt-hosts.ini"), inventory).unwrap();
        std::fs::write(
            repo.join("ops/ansible/group_vars/pasture_hosts/vars.yml"),
            vars,
        )
        .unwrap();
        repo
    }

    fn targets_options(from: u32, to: u32, obs_only: bool, dry_run: bool) -> Options<'static> {
        Options {
            ack: "",
            env: "pasture",
            site: "pasture",
            profile: Some("lan"),
            from,
            to,
            skip_obs: false,
            obs_only,
            dry_run,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        }
    }

    /// Before phase 1, a run that reaches phase 14 refuses a declared machine
    /// with a host whose play is not in the tree (GB-377); `--obs-only` builds
    /// no such machine, and a declared one with no host yet is not built.
    #[test]
    fn a_phase_14_machine_with_a_host_and_no_play_is_refused_before_phase_1() {
        let site = lan_site(false, false);
        let repo = targets_tree(
            "has_breakglass_node: true\n",
            "[pasture_breakglass_hosts]\nbg-1 ansible_host=192.0.2.5\n",
        );
        let e = check_targets(&repo, &site, &targets_options(14, 14, false, false)).unwrap_err();
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-377"),
            "{e}"
        );
        assert!(e.to_string().contains("breakglass-nodes.yml"), "{e}");
        assert!(
            check_targets(&repo, &site, &targets_options(14, 14, true, false)).is_ok(),
            "--obs-only builds no phase-14 machine"
        );
        let no_host = targets_tree("has_breakglass_node: true\n", "");
        assert!(
            check_targets(&no_host, &site, &targets_options(14, 14, false, false)).is_ok(),
            "a declared machine with no host yet is not built"
        );
    }

    /// A machine phase 14 builds must have its type's inputs before phase 1
    /// (GB-414); a dry run and an `--obs-only` run do not ask.
    #[test]
    fn a_phase_14_machine_without_its_inputs_is_refused_only_by_a_run_that_builds_it() {
        let site = lan_site(false, false);
        let repo = targets_tree(
            "has_breakglass_node: true\nhas_network_jump_node: true\n",
            "[pasture_breakglass_hosts]\nbg-1 ansible_host=192.0.2.5\n[pasture_network_jump_hosts]\nnj-1 ansible_host=192.0.2.6\n",
        );
        assert_eq!(
            code_of(check_targets(
                &repo,
                &site,
                &targets_options(14, 14, false, false)
            ))
            .as_deref(),
            Some("GB-414")
        );
        assert!(
            check_targets(&repo, &site, &targets_options(14, 14, false, true)).is_ok(),
            "a dry run plans"
        );
        assert!(
            check_targets(&repo, &site, &targets_options(14, 14, true, false)).is_ok(),
            "--obs-only builds no phase-14 machine"
        );
    }

    /// The obs host's plays are asked for only on a site with an obs host and a
    /// run that reaches one of its legs (phases 2 and 9).
    #[test]
    fn the_obs_legs_plays_are_asked_for_only_when_a_leg_runs() {
        let repo = crate::testdir::path("gb-check-obs-legs-");
        let mut site = lan_site(false, false);
        assert!(
            check_targets(&repo, &site, &targets_options(1, 14, false, false)).is_ok(),
            "no obs host"
        );
        site.obs = true;
        let e = check_targets(&repo, &site, &targets_options(9, 9, false, false)).unwrap_err();
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-377"),
            "{e}"
        );
        assert!(
            check_targets(&repo, &site, &targets_options(3, 8, false, false)).is_ok(),
            "no leg starts in 3..8"
        );
    }
}
